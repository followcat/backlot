//! B4 slice 5: the role-side dispatch when `BACKLOT_ROLE_TOKEN` is set.
//!
//! `maybe_run` reaches here for any studio command on a machine role. The
//! command is parsed once, its identity is checked exactly as the local path
//! does (a pinned `BACKLOT_TASK`/`BACKLOT_ROLE`/`BACKLOT_STUDIO` cannot be
//! claimed away by a flag), and a verb the token branch carries is posted
//! through the role's document pair and the hub's answer is printed. A
//! person-only verb is refused here — exactly as the hub refuses it — and
//! never posts a request. A verb the pair does not carry is refused too: it
//! must not fall through to an ordinary `run` whose `BACKLOT_STATE_DIR` names
//! the hub's path (missing, or holding the machine's own studios). Only the
//! commands that never touch a ledger (`help`, `guide`, `skill`) fall through.

use std::process::ExitCode;

use crate::args::{Cmd, parse};
use crate::cli::{Env, Fail};
use crate::role_map::{carries, to_action};

/// Parse `args` and decide. `Some(code)` when the token branch handled the
/// command (its output or failure printed); `None` to fall through to the
/// ordinary path for a ledger-free command.
pub fn maybe_role(args: &[String], env: &Env) -> Option<ExitCode> {
    let (common, cmd) = match parse(args) {
        Ok(parsed) => parsed,
        Err(e) => return Some(report(Err(e))),
    };
    // The pinned identity is the role's: a flag that disagrees is refused
    // before anything else, exactly as `cli::run` checks it.
    if let Err(e) = crate::cli::check_identity(&common, env) {
        return Some(report(Err(e)));
    }
    if let Some(refusal) = person_only(env, &cmd) {
        return Some(report(Err(refusal)));
    }
    if !carries(&cmd) {
        // A command that never touches a ledger keeps the ordinary path; any
        // other uncarried verb is refused rather than run against the hub's
        // state dir on the machine.
        if ledger_free(&cmd) {
            return None;
        }
        return Some(report(Err(Fail::refused(format!(
            "{} is not available to a machine role yet (B4)",
            verb_name(&cmd)
        )))));
    }
    let mut cmd = cmd;
    // The request's task: the flag (`--task`), else the pinned `BACKLOT_TASK`.
    let task = common.task.clone().or_else(|| {
        env.get("BACKLOT_TASK")
            .filter(|s| !s.is_empty())
            .map(String::from)
    });
    if let Cmd::AskRun {
        argv, cwd, command, ..
    } = &mut cmd
    {
        match crate::hcard_outward::validate_ask_run_machine(env, cwd.as_deref(), argv) {
            Ok((cmd_text, eff_cwd)) => {
                *cwd = Some(eff_cwd);
                *command = Some(cmd_text);
            }
            Err(e) => return Some(report(Err(e))),
        }
    }
    let endpoint = role_endpoint(env);
    let action = match to_action(&cmd, task) {
        Ok(action) => action,
        Err(e) => return Some(report(Err(e))),
    };
    let wait = role_wait(env);
    let out = crate::role_map::run(env, action, endpoint, wait);
    Some(report(out))
}

fn role_wait(env: &Env) -> std::time::Duration {
    env.get("BACKLOT_ROLE_WAIT_MS")
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map(|ms| std::time::Duration::from_millis(ms).min(crate::role_client::DEFAULT_WAIT))
        .unwrap_or(crate::role_client::DEFAULT_WAIT)
}

/// The commands a machine role may run on its own without a ledger: `help`,
/// `guide` and `skill`. Everything else that is neither carried nor
/// person-only is refused.
fn ledger_free(cmd: &Cmd) -> bool {
    matches!(cmd, Cmd::Help(_) | Cmd::Guide { .. } | Cmd::Skill(_))
}

/// The command word a refusal names — only verbs that are neither carried
/// nor person-only reach this (the rest are handled before the refusal).
fn verb_name(cmd: &Cmd) -> &'static str {
    match cmd {
        Cmd::AskAcknowledge { .. } => "ask acknowledged",
        Cmd::CastSuggest { .. } => "cast --suggest",
        Cmd::Hollywood(_) | Cmd::TellHollywood { .. } => "hollywood",
        Cmd::HouseRule(_) => "house-rule",
        Cmd::Metrics { .. } => "metrics",
        Cmd::Digest { .. } => "digest",
        Cmd::Runners { .. } => "runners",
        Cmd::Repos { .. } => "repos",
        Cmd::CheckRun { .. } => "check-run",
        Cmd::StudioList { .. } => "studio list",
        Cmd::StudioMigrate { .. } => "studio migrate",
        _ => "this command",
    }
}

/// Person-only verbs: refused before any request is built, the same wording
/// the hub's own gate uses. These are the actions a role may never take.
fn person_only(env: &Env, cmd: &Cmd) -> Option<Fail> {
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
        // A cast change's `--dry-run` writes nothing, so a role may run
        // it; applying stays the user's.
        Cmd::StudioCast(crate::args::CastCmd::Set { dry_run: false, .. }) => {
            Some(Fail::refused("changing the studio cast is the user's"))
        }
        Cmd::StudioCheck(_) => Some(Fail::refused("changing studio checks is the user's call")),
        Cmd::StudioMemberAdd { .. } => Some(Fail::refused(
            "adding a repository to a studio is the user's call",
        )),
        Cmd::StudioCoach { .. } => Some(Fail::refused("muting coaching is the user's call")),
        Cmd::StudioHold { .. } | Cmd::StudioUnhold => {
            let role = env.get("BACKLOT_ROLE").unwrap_or("role");
            Some(Fail::refused(format!(
                "role '{role}' cannot do this; the user or hollywood can"
            )))
        }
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
        | Cmd::StageService { .. }
        | Cmd::MachineInstall { .. } => {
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

/// Exit code when the role CLI's hub reply wait times out (EX_TEMPFAIL —
/// distinct from a `1` refusal or `2` usage error).
pub(crate) const EXIT_UNAVAILABLE: u8 = 75;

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
        Err(Fail::Unavailable(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(EXIT_UNAVAILABLE)
        }
        Err(Fail::Refused(msg) | Fail::Core(msg)) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}
