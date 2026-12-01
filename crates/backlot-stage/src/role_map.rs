//! B4 slice 5: a machine role's `backlot` request builder.
//!
//! `maybe_run` branches here when `BACKLOT_ROLE_TOKEN` is set. Only the
//! ledger verbs travel: `deliver`, `progress`, `tell`, `ask`, `block`,
//! `review`, `finding`, `task`, `cast`, `report`, and the reads `status`,
//! `records`, `msg show` and `card show`. Person-only verbs never reach
//! this branch — `carries` refuses them, and they fall through to the same
//! gate the hub applies.
//!
//! File arguments (`--report`, `--file`, `--text` body) are read **on the
//! machine** and travel as text inside the request. One body is capped at
//! 256 KiB.

use std::path::Path;

use backlot_model::role_wire::{RoleAction, RoleEnvelope};
use hc_proto::client::Client;
use hc_proto::endpoint::Endpoint;

use backlot_model::event::TaskStateChange;

use crate::args::{CardCmd, Cmd, TextSource};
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

/// Whether a parsed command is one the token branch carries. Pure — it reads
/// no file — so the dispatcher can test it before touching the machine.
pub fn carries(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Deliver { .. }
            | Cmd::Progress { .. }
            | Cmd::Tell { .. }
            | Cmd::Ask { .. }
            | Cmd::Block { .. }
            | Cmd::Review { .. }
            | Cmd::Finding { .. }
            | Cmd::TaskNew { .. }
            | Cmd::TaskState {
                change: TaskStateChange::Paused
                    | TaskStateChange::Resumed
                    | TaskStateChange::Abandoned,
                ..
            }
            | Cmd::Cast { .. }
            | Cmd::Report { .. }
            | Cmd::Status { .. }
            | Cmd::Records { .. }
            | Cmd::MsgShow { .. }
            | Cmd::Card(CardCmd::Show { .. })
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
        } => RoleAction::Deliver {
            task,
            commits: commits.clone(),
            report: read_body(report, "--report")?,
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
            text: read_text_source(source)?,
            ask: *ask,
            note: *note,
            answer: *answer,
        },
        Cmd::Ask { file } => RoleAction::Ask {
            text: read_body(file, "--file")?,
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
        } => RoleAction::Review {
            task,
            delivery: *delivery,
            verdict: *verdict,
            conclusion: conclusion.clone(),
            findings: match findings {
                Some(f) => Some(read_body(f, "--findings")?),
                None => None,
            },
            upstream_changes: match upstream_changes {
                Some(f) => Some(read_body(f, "--upstream-changes")?),
                None => None,
            },
        },
        Cmd::Finding { delivery, findings } => RoleAction::Finding {
            task,
            delivery: *delivery,
            findings: read_body(findings, "--findings")?,
        },
        Cmd::TaskNew {
            title,
            task_kind,
            acceptance_file,
            depends_on,
        } => RoleAction::TaskNew {
            title: title.clone(),
            task_kind: task_kind.clone(),
            acceptance: read_body(acceptance_file, "--acceptance-file")?,
            depends_on: depends_on.clone(),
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
            text: read_body(file, "--file")?,
        },
        Cmd::Status { json, all } => RoleAction::Status {
            json: *json,
            all: *all,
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
        _ => {
            return Err(Fail::refused("not a request the role document carries"));
        }
    })
}

/// Run one action through the pair: build the envelope, post it to the
/// local core, wait, return the hub's answer text.
pub(crate) async fn run_action(
    link: &RoleLink,
    action: RoleAction,
    timeout: std::time::Duration,
) -> Result<String, Fail> {
    let ts_ms = crate::live::now_ms();
    let envelope = RoleEnvelope::new(new_req_id(), ts_ms, &action)
        .map_err(|e| Fail::refused(format!("request encode: {e}")))?;
    let ack = link.request(&envelope, timeout).await?;
    ack_text(ack)
}

/// The whole token branch for one carried command: connect to the role's core
/// (the machine's own, pinned by the env), post, wait, print the answer.
pub fn run(
    env: &Env,
    action: RoleAction,
    endpoint: Option<Endpoint>,
    timeout: std::time::Duration,
) -> Result<String, Fail> {
    let token = env
        .get("BACKLOT_ROLE_TOKEN")
        .ok_or_else(|| Fail::refused("no role token"))?;
    let rid = backlot_model::role_wire::role_rid(token);
    if !backlot_model::role_wire::valid_rid(&rid) {
        return Err(Fail::refused("the role token does not derive a usable id"));
    }
    let rt = crate::link::runtime()?;
    rt.block_on(async move {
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
        let link = RoleLink { rid, client };
        run_action(&link, action, timeout).await
    })
}
