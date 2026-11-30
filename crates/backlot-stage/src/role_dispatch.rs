//! B4 slice 5: the role-side dispatch when `BACKLOT_ROLE_TOKEN` is set.
//!
//! `maybe_run` reaches here for any studio command on a machine role. The
//! command is parsed once; a verb the token branch carries is posted through
//! the role's document pair and the hub's answer is printed. A person-only
//! verb is refused here — exactly as the hub refuses it — and never posts a
//! request: the token branch opens no new path to it. Any other verb falls
//! back to the ordinary path (`None`), which on a machine has no ledger and
//! fails the way it always has.

use std::process::ExitCode;

use crate::args::{Cmd, parse};
use crate::cli::{Env, Fail};
use crate::role_map::{carries, to_action};

/// Parse `args` and decide. `Some(code)` when the token branch handled the
/// command (its output or failure printed); `None` to fall through.
pub fn maybe_role(args: &[String], env: &Env) -> Option<ExitCode> {
    let (_common, cmd) = match parse(args) {
        Ok(parsed) => parsed,
        Err(e) => return Some(report(Err(e))),
    };
    if let Some(refusal) = person_only(&cmd) {
        return Some(report(Err(refusal)));
    }
    if !carries(&cmd) {
        return None;
    }
    let endpoint = role_endpoint(env);
    let action = match to_action(env, &cmd) {
        Ok(action) => action,
        Err(e) => return Some(report(Err(e))),
    };
    let out = crate::role_map::run(env, action, endpoint, crate::role_client::DEFAULT_WAIT);
    Some(report(out))
}

/// Person-only verbs: refused before any request is built, the same wording
/// the hub's own gate uses. These are the actions a role may never take.
fn person_only(cmd: &Cmd) -> Option<Fail> {
    match cmd {
        Cmd::Card(crate::args::CardCmd::Apply { .. })
        | Cmd::Card(crate::args::CardCmd::Cancel { .. }) => {
            Some(Fail::refused("a card is applied or cancelled by the user"))
        }
        Cmd::Recast { .. } => Some(Fail::refused(
            "a recast is the user's — BACKLOT_ROLE is set",
        )),
        Cmd::Restart { .. } => Some(Fail::refused(
            "a restart is the user's — BACKLOT_ROLE is set",
        )),
        Cmd::Approve { .. } => Some(Fail::refused(
            "approvals are the user's — BACKLOT_ROLE is set",
        )),
        Cmd::Permit(_) | Cmd::PermsRevoke { .. } => Some(Fail::refused(
            "permissions are the user's — BACKLOT_ROLE is set",
        )),
        Cmd::Design(crate::args::DesignCmd::Sign { .. }) => Some(Fail::refused(
            "signing off the opening design is the user's call",
        )),
        Cmd::StudioCast(crate::args::CastCmd::Set { .. }) => {
            Some(Fail::refused("changing the studio cast is the user's"))
        }
        Cmd::StudioCheck(_) => Some(Fail::refused("changing studio checks is the user's call")),
        Cmd::StudioFinish { .. } | Cmd::StudioReopen { .. } => Some(Fail::refused(
            "finishing or reopening the studio is the user's call",
        )),
        Cmd::StudioNew { .. }
        | Cmd::StudioDelete { .. }
        | Cmd::StudioPrune { .. }
        | Cmd::StudioRestore { .. }
        | Cmd::Server(_)
        | Cmd::StageStart
        | Cmd::StageStop
        | Cmd::StageRun
        | Cmd::StageWatch { .. }
        | Cmd::StageService { .. } => {
            Some(Fail::refused("this command is the person's, not a role's"))
        }
        _ => None,
    }
}

/// The role's local core endpoint. The terminal carries `HC_SESSION` and,
/// when backlot started the core itself, `HC_SOCKET`, so the ordinary
/// resolution finds the machine's own core. `None` falls back to `link`.
fn role_endpoint(env: &Env) -> Option<hc_proto::endpoint::Endpoint> {
    hc_proto::endpoint::resolve(
        &crate::link::endpoint_env(env),
        None,
        None,
        &hc_proto::endpoint::Sys,
    )
    .ok()
}

fn report(out: Result<String, Fail>) -> ExitCode {
    match out {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(Fail::Usage(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(2)
        }
        Err(Fail::Refused(msg) | Fail::Core(msg)) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}
