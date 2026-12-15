//! B4 slice 5: a machine role's `backlot` request builder.
//!
//! `maybe_run` branches here when `BACKLOT_ROLE_TOKEN` is set. Every verb a
//! role's prompt tells it to run travels — `deliver`, `progress`, `tell`,
//! `ask`, `block`, `review`, `finding`, `task`, `cast`, `report`,
//! `req revise`, `plan request|publish`, `dispatch`, `halt`, `resume`,
//! `decide`, `repo-note propose`, `priority`, `correct`, `close`, `reopen`,
//! `attention clear`, `report show`, the `design` subcommands a role runs,
//! and the reads `status`, `records`, `msg show` and `card show`. `ask --run`
//! (slice 7) is the only ledger verb still uncarried. Person-only verbs never
//! reach this branch — `carries` refuses them, and they fall through to the
//! same gate the hub applies.
//!
//! File arguments (`--report`, `--file`, `--text` body, and a file a verb
//! reads such as `plan publish`'s plan) are read **on the machine** and
//! travel inside the request. One body is capped at 256 KiB. A body read from
//! a file also carries that file's basename ([`RoleBody`]) — checked with
//! `valid_body_name` — so the hub stages it under the same name the local verb
//! records; a `--text`/`--stdin` body carries no name. A verb that needs
//! several files carries a `{name: RoleBody}` map.

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::role_wire::{RoleAction, RoleBody, valid_body_name};
use hc_proto::client::Client;
use hc_proto::endpoint::Endpoint;

use backlot_model::event::TaskStateChange;

use crate::args::{CardCmd, Cmd, RepoNoteCmd, TextSource};
use crate::args_design::{DesignCmd, QuestionInput};
use crate::cli::{Env, Fail};
use crate::role_client::{RoleLink, ack_text, new_req_id};

/// Read one role-side body (`--report`, `--file`, `--text`) on the machine,
/// capped at the role wire's 256 KiB body limit. `-` is the process stdin.
fn read_body(path: &Path, flag: &str) -> Result<String, Fail> {
    let body = if path == Path::new("-") {
        std::io::read_to_string(std::io::stdin())
            .map_err(|e| Fail::refused(format!("{flag} -: {e}")))?
    } else {
        std::fs::read_to_string(path)
            .map_err(|e| Fail::usage(format!("{flag}: file not found: {e}")))?
    };
    RoleLink::check_body(flag, &body)?;
    Ok(body)
}

/// Read one role-side body that is copied into the ledger, carrying the
/// source file's basename so the hub stages it under the same leaf the local
/// verb records. The name is checked here (`valid_body_name`) — a leaf with a
/// directory part, `..`, a control character or over the length cap is
/// refused before the request is built. `-` (stdin) carries no name.
fn read_named(path: &Path, flag: &str) -> Result<RoleBody, Fail> {
    let body = read_body(path, flag)?;
    if path == Path::new("-") {
        return Ok(RoleBody::unnamed(body));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| Fail::refused(format!("{flag}: '{}' names no file", path.display())))?;
    if !valid_body_name(&name) {
        return Err(Fail::refused(format!(
            "{flag}: '{}' is not a usable file name (no folder, no '..', no control characters, at most {} characters)",
            name,
            backlot_model::role_wire::MAX_BODY_NAME_CHARS
        )));
    }
    Ok(RoleBody::named(body, name))
}

fn read_text_source(source: &TextSource) -> Result<String, Fail> {
    match source {
        TextSource::Text(t) => {
            RoleLink::check_body("--text", t)?;
            Ok(t.clone())
        }
        TextSource::File(p) => read_body(p, "--file"),
        TextSource::Stdin => {
            let body = std::io::read_to_string(std::io::stdin())
                .map_err(|e| Fail::refused(format!("--stdin: {e}")))?;
            RoleLink::check_body("--stdin", &body)?;
            Ok(body)
        }
    }
}

/// A `TextSource` as a [`RoleBody`]: a `--file` body carries its basename; a
/// `--text`/`--stdin` body has none (the hub stages it under the local name).
fn read_text_body(source: &TextSource) -> Result<RoleBody, Fail> {
    match source {
        TextSource::File(p) => read_named(p, "--file"),
        TextSource::Text(t) => {
            RoleLink::check_body("--text", t)?;
            Ok(RoleBody::unnamed(t.clone()))
        }
        TextSource::Stdin => {
            let body = std::io::read_to_string(std::io::stdin())
                .map_err(|e| Fail::refused(format!("--stdin: {e}")))?;
            RoleLink::check_body("--stdin", &body)?;
            Ok(RoleBody::unnamed(body))
        }
    }
}

/// Whether a parsed command is one the token branch carries. Pure — it reads
/// no file — so the dispatcher can test it before touching the machine.
pub fn carries(cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Deliver { .. }
        | Cmd::Progress { .. }
        | Cmd::Tell { .. }
        | Cmd::Ask { .. }
        | Cmd::AskPrompt { .. }
        | Cmd::AskRun { .. }
        | Cmd::AskRemote { .. }
        | Cmd::Block { .. }
        | Cmd::Review { .. }
        | Cmd::Finding { .. }
        | Cmd::Verdict { .. }
        | Cmd::Dispute { .. }
        | Cmd::Cast { .. }
        | Cmd::Report { .. }
        | Cmd::Status { .. }
        | Cmd::Records { .. }
        | Cmd::MsgShow { .. }
        | Cmd::RepoNote(RepoNoteCmd::Propose { .. })
        | Cmd::Correct { .. }
        | Cmd::AttentionClear { .. }
        | Cmd::ReportShow { .. }
        | Cmd::ReqRevise { .. }
        | Cmd::PlanRequest
        | Cmd::PlanPublish { .. }
        | Cmd::Dispatch { .. }
        | Cmd::Halt { .. }
        | Cmd::Resume { .. }
        | Cmd::Decide { .. } => true,
        Cmd::Card(CardCmd::Show { .. }) => true,
        Cmd::TaskNew { .. } | Cmd::TaskSupervise => true,
        Cmd::TaskState {
            change: TaskStateChange::Paused | TaskStateChange::Resumed | TaskStateChange::Abandoned,
            ..
        } => true,
        // `priority`, `close` and `reopen` are the user's or the director's;
        // carried, they reach the hub's own role gate, which refuses others.
        Cmd::Priority { .. } | Cmd::Close { .. } | Cmd::Reopen { .. } => true,
        Cmd::Design(dcmd) => design_carried(dcmd),
        _ => false,
    }
}

/// The `design` subcommands a role runs through its documents. `sign` is the
/// person's (refused as person-only) and is not carried.
fn design_carried(cmd: &DesignCmd) -> bool {
    matches!(
        cmd,
        DesignCmd::Open { .. }
            | DesignCmd::Write { .. }
            | DesignCmd::Supplement { .. }
            | DesignCmd::Note { .. }
            | DesignCmd::Next
            | DesignCmd::Show { .. }
    )
}

/// Translate a role command into a [`RoleAction`], reading any file body on
/// the machine. `task` is the request's task — `--task`, else `BACKLOT_TASK`
/// — resolved by the dispatcher; the hub decides whether a role may name it
/// (an actor key's task is always its own). A command `carries` rejects is a
/// programming error here.
pub fn to_action(cmd: &Cmd, task: Option<String>) -> Result<RoleAction, Fail> {
    Ok(match cmd {
        Cmd::Deliver {
            commits,
            report,
            checks,
            usage,
            ..
        } => RoleAction::Deliver {
            task,
            commits: commits.clone(),
            report: read_named(report, "--report")?,
            checks: checks.clone(),
            usage: usage.clone(),
        },
        Cmd::Progress { source, kind } => RoleAction::Progress {
            text: read_text_source(source)?,
            progress_kind: *kind,
        },
        Cmd::Tell {
            role,
            source,
            ask,
            note,
            answer,
        } => RoleAction::Tell {
            role: role.clone(),
            text: read_text_body(source)?,
            ask: *ask,
            note: *note,
            answer: *answer,
        },
        Cmd::Ask { file } => RoleAction::Ask {
            text: read_named(file, "--file")?,
        },
        Cmd::AskPrompt { role, advise, why } => RoleAction::AskPrompt {
            role: role.clone(),
            advise: *advise,
            why: why.clone(),
        },
        Cmd::AskRun {
            argv,
            why,
            cwd,
            command,
            evidence,
        } => RoleAction::AskRun {
            argv: argv.clone(),
            why: why.clone(),
            cwd: cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            command: command.clone(),
            evidence: *evidence,
        },
        Cmd::AskRemote { hosts, why } => RoleAction::AskRemote {
            hosts: hosts.clone(),
            why: why.clone(),
        },
        Cmd::Block { reason } => RoleAction::Block {
            task,
            reason: reason.clone(),
        },
        Cmd::Review {
            delivery,
            verdict,
            conclusion,
            findings,
            upstream_changes,
            follow_ups,
        } => RoleAction::Review {
            task,
            delivery: *delivery,
            verdict: *verdict,
            conclusion: conclusion.clone(),
            findings: match findings {
                Some(f) => Some(read_named(f, "--findings")?),
                None => None,
            },
            upstream_changes: match upstream_changes {
                Some(f) => Some(read_named(f, "--upstream-changes")?),
                None => None,
            },
            follow_ups: match follow_ups {
                Some(f) => Some(read_named(f, "--follow-ups")?),
                None => None,
            },
        },
        Cmd::Finding { delivery, findings } => RoleAction::Finding {
            task,
            delivery: *delivery,
            findings: read_named(findings, "--findings")?,
        },
        Cmd::Verdict {
            verdict,
            report,
            findings,
            follow_ups,
            usage,
        } => RoleAction::Verdict {
            task,
            verdict: *verdict,
            report: read_named(report, "--report")?,
            findings: match findings {
                Some(f) => Some(read_named(f, "--findings")?),
                None => None,
            },
            follow_ups: match follow_ups {
                Some(f) => Some(read_named(f, "--follow-ups")?),
                None => None,
            },
            usage: usage.clone(),
        },
        Cmd::Dispute { reason } => RoleAction::Dispute {
            task,
            reason: reason.clone(),
        },
        Cmd::TaskSupervise => RoleAction::TaskSupervise {
            task: task
                .ok_or_else(|| crate::args::usage("missing --task", crate::args_usage::U_TASK))?,
        },
        Cmd::TaskNew {
            title,
            task_kind,
            acceptance_file,
            depends_on,
            supervised,
            ..
        } => RoleAction::TaskNew {
            title: title.clone(),
            task_kind: task_kind.clone(),
            acceptance: read_named(acceptance_file, "--acceptance-file")?,
            depends_on: depends_on.clone(),
            supervised: *supervised,
        },
        Cmd::TaskState { change, reason } => RoleAction::TaskState {
            task,
            change: *change,
            reason: reason.clone(),
        },
        Cmd::Cast {
            actor,
            reason,
            priority,
            readonly,
        } => RoleAction::Cast {
            task,
            actor: actor.clone(),
            reason: reason.clone(),
            priority: *priority,
            readonly: *readonly,
        },
        Cmd::Report { node, file } => RoleAction::Report {
            node: node.clone(),
            text: read_named(file, "--file")?,
        },
        Cmd::Status { json, all, full } => RoleAction::Status {
            json: *json,
            all: *all,
            full: *full,
        },
        Cmd::Records { json, all, kind } => RoleAction::Records {
            json: *json,
            all: *all,
            record_kind: kind.clone(),
        },
        Cmd::MsgShow { seq, json } => RoleAction::MsgShow {
            seq: *seq,
            json: *json,
        },
        Cmd::Card(CardCmd::Show { id }) => RoleAction::CardShow { id: *id },
        Cmd::Design(dcmd) => design_action(dcmd)?,
        Cmd::Decide {
            id,
            file,
            supersedes,
            notify,
        } => RoleAction::Decide {
            id: id.clone(),
            body: read_body(file, "--file")?,
            supersedes: supersedes.clone(),
            notify: notify.clone(),
        },
        Cmd::ReqRevise { source, summary } => RoleAction::ReqRevise {
            body: read_text_source(source)?,
            summary: summary.clone(),
        },
        Cmd::PlanRequest => RoleAction::PlanRequest,
        Cmd::PlanPublish { plan_kind, file } => RoleAction::PlanPublish {
            plan_kind: *plan_kind,
            body: read_named(file, "--file")?,
        },
        Cmd::Dispatch { file } => RoleAction::Dispatch {
            body: read_named(file, "--file")?,
        },
        Cmd::Halt { reason } => RoleAction::Halt {
            reason: reason.clone(),
        },
        Cmd::Resume {
            note,
            false_positive,
        } => RoleAction::Resume {
            note: note.clone(),
            false_positive: *false_positive,
        },
        Cmd::RepoNote(RepoNoteCmd::Propose {
            id,
            text,
            why,
            member,
            repo,
        }) => RoleAction::RepoNotePropose {
            id: id.clone(),
            text: text.clone(),
            why: why.clone(),
            member: member.clone(),
            repo: repo.clone(),
        },
        Cmd::Priority { level } => RoleAction::Priority {
            task,
            level: *level,
        },
        Cmd::Correct { event, reason, set } => RoleAction::Correct {
            event: *event,
            reason: reason.clone(),
            set: set.clone(),
        },
        Cmd::Close { person } => RoleAction::Close {
            person: person.clone(),
        },
        Cmd::Reopen { person } => RoleAction::Reopen {
            person: person.clone(),
        },
        Cmd::AttentionClear { target } => RoleAction::AttentionClear { target: *target },
        Cmd::ReportShow { file } => RoleAction::ReportShow {
            file: file.to_string_lossy().into_owned(),
        },
        _ => {
            return Err(Fail::refused("not a request the role document carries"));
        }
    })
}

/// The `design` subcommands as a [`RoleAction`], reading every body on the
/// machine. `--question @file` and `--questions-file`/`--checks-file` bodies
/// travel with the request; `sign` never reaches here (the dispatcher refuses
/// it as person-only).
fn design_action(cmd: &DesignCmd) -> Result<RoleAction, Fail> {
    Ok(match cmd {
        DesignCmd::Open {
            req,
            suggest_skip,
            reason,
        } => RoleAction::DesignOpen {
            req: *req,
            suggest_skip: *suggest_skip,
            reason: reason.clone(),
        },
        DesignCmd::Write {
            slot,
            file,
            refs,
            questions,
            questions_file,
            checks_file,
        } => {
            let mut inline = Vec::with_capacity(questions.len());
            for q in questions {
                match q {
                    QuestionInput::Inline(raw) => inline.push(raw.clone()),
                    QuestionInput::File(path) => inline.push(read_body(path, "--question")?),
                }
            }
            let mut files = BTreeMap::new();
            if let Some(path) = questions_file {
                files.insert(
                    "questions".to_string(),
                    read_named(path, "--questions-file")?,
                );
            }
            if let Some(path) = checks_file {
                files.insert("checks".to_string(), read_named(path, "--checks-file")?);
            }
            RoleAction::DesignWrite {
                slot: *slot,
                refs: refs.clone(),
                questions: inline,
                body: read_named(file, "--file")?,
                files,
            }
        }
        DesignCmd::Supplement { file, refs } => RoleAction::DesignSupplement {
            body: read_named(file, "--file")?,
            refs: refs.clone(),
        },
        DesignCmd::Note { from: _, source } => RoleAction::DesignNote {
            body: read_text_body(source)?,
        },
        DesignCmd::Next => RoleAction::DesignNext,
        DesignCmd::Show {
            version,
            round,
            json,
        } => RoleAction::DesignShow {
            version: *version,
            round: *round,
            json: *json,
        },
        DesignCmd::Sign { .. } => {
            return Err(Fail::refused(
                "signing off the opening design is the user's call",
            ));
        }
    })
}

/// Run one action through the pair: build and sign the envelope, post it to
/// the local core, wait, return the hub's answer text.
pub(crate) async fn run_action(
    link: &RoleLink,
    action: RoleAction,
    timeout: std::time::Duration,
) -> Result<String, Fail> {
    let ts_ms = crate::live::now_ms();
    let envelope = link.sign(new_req_id(), ts_ms, &action)?;
    let ack = link.request(&envelope, timeout).await?;
    ack_text(ack)
}

/// Connect to the role's local core, open a signed [`RoleLink`], and execute
/// `work` under `timeout`. Shared by carried verbs and fire-and-forget guard
/// refusal reporting.
async fn with_role_link<F, Fut, T>(
    env: &Env,
    endpoint: Option<Endpoint>,
    work: F,
) -> Result<T, Fail>
where
    F: FnOnce(RoleLink) -> Fut,
    Fut: std::future::Future<Output = Result<T, Fail>>,
{
    let token = env
        .get("BACKLOT_ROLE_TOKEN")
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| Fail::refused("no role token"))?
        .to_string();
    let rid = backlot_model::role_wire::role_rid(&token);
    if !backlot_model::role_wire::valid_rid(&rid) {
        return Err(Fail::refused("the role token does not derive a usable id"));
    }
    let client = match endpoint {
        Some(ep) => Client::connect(&ep, None)
            .await
            .map_err(|e| Fail::refused(format!("cannot reach the role's core: {e}")))?,
        None => match crate::link::connect(env, None, None).await {
            Ok(link) => link.client,
            Err(e) => {
                return Err(Fail::refused(format!(
                    "cannot reach the role's core: {}",
                    e.message()
                )));
            }
        },
    };
    let link = RoleLink::new(&token, client)?;
    work(link).await
}

/// The whole token branch for one carried command: connect to the role's core
/// (the machine's own, pinned by the env), sign with `BACKLOT_ROLE_TOKEN`,
/// post, wait, print the answer.
pub fn run(
    env: &Env,
    action: RoleAction,
    endpoint: Option<Endpoint>,
    timeout: std::time::Duration,
) -> Result<String, Fail> {
    let rt = crate::link::runtime()?;
    rt.block_on(with_role_link(env, endpoint, |link| async move {
        run_action(&link, action, timeout).await
    }))
}

/// Sign and append one [`RoleAction`] to `bl.r.<rid>` without waiting for hub
/// acknowledgement, bounded by `timeout` on a dedicated OS thread so callers
/// inside or outside a tokio runtime never panic or stall waiting on the hub.
pub(crate) fn post_fire_and_forget(
    env: &Env,
    action: RoleAction,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let owned_env = Env {
        vars: env.vars.clone(),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("backlot-role-post".into())
        .spawn(move || {
            let res = (|| -> Result<(), String> {
                let rt = crate::link::runtime().map_err(|e| e.message().to_string())?;
                rt.block_on(async move {
                    tokio::time::timeout(
                        timeout,
                        with_role_link(&owned_env, None, |link| async move {
                            let ts_ms = crate::live::now_ms();
                            let envelope = link.sign(new_req_id(), ts_ms, &action)?;
                            link.append(&envelope).await
                        }),
                    )
                    .await
                    .map_err(|_| "timed out posting role request".to_string())?
                    .map_err(|e| e.message().to_string())
                })
            })();
            let _ = tx.send(res);
        })
        .map_err(|e| format!("spawn role post thread: {e}"))?;
    rx.recv_timeout(timeout)
        .map_err(|_| "timed out waiting for role post".to_string())?
}
