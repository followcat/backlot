//! Dispatch `--remote <host>` reads to the remote core instead of
//! scanning the same core id underneath the local machine's state root.

use crate::args::{CastCmd, Cmd, Common};
use crate::cli::{Env, Fail};
use crate::{link, remote_exec};

/// Forward a supported read, refuse a state-resolving command this
/// transport does not support, or answer `None` for commands with their
/// own endpoint-aware/local meaning.
pub(crate) fn route(
    args: &[String],
    common: &Common,
    cmd: &Cmd,
    env: &Env,
) -> Option<Result<String, Fail>> {
    let target = common.remote.as_deref()?;
    if common.server.is_some() {
        return Some(Err(Fail::usage(
            "--server cannot be combined with --remote or --session",
        )));
    }
    if is_forwarded_read(cmd) {
        let argv = forwarded_args(args);
        return Some(
            link::runtime()
                .and_then(|rt| rt.block_on(remote_exec::run_backlot(env, common, target, &argv))),
        );
    }
    if has_own_remote_meaning(cmd) {
        return None;
    }
    let label = command_label(args);
    Some(Err(Fail::refused(format!(
        "`--remote` is not supported for `{label}`; run it on {target}, or use `--server`"
    ))))
}

fn is_forwarded_read(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::StudioList { .. }
            | Cmd::Status { .. }
            | Cmd::Records { .. }
            | Cmd::MsgShow { .. }
            | Cmd::StudioCast(CastCmd::Show { .. })
    )
}

fn has_own_remote_meaning(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Help(_)
            | Cmd::StudioNew { .. }
            | Cmd::StudioDelete { .. }
            | Cmd::StageStart
            | Cmd::StageStop
            | Cmd::Server(_)
            | Cmd::MachineInstall { .. }
            | Cmd::Guide { .. }
            | Cmd::Skill(_)
            | Cmd::Runners { .. }
    )
}

/// The remote command is the caller's command line minus local-only
/// endpoint/caller flags. `--session` stays in place so `remote_exec`
/// can replace it with the endpoint's remote session.
fn forwarded_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if matches!(arg, "--remote" | "--as" | "--via" | "--server") {
            i += 2;
            continue;
        }
        if arg.starts_with("--remote=")
            || arg.starts_with("--as=")
            || arg.starts_with("--via=")
            || arg.starts_with("--server=")
        {
            i += 1;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

fn command_label(args: &[String]) -> String {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if matches!(
            arg,
            "--studio" | "--as" | "--task" | "--session" | "--remote" | "--server" | "--via"
        ) {
            i += 2;
        } else if arg.starts_with("--studio=")
            || arg.starts_with("--as=")
            || arg.starts_with("--task=")
            || arg.starts_with("--session=")
            || arg.starts_with("--remote=")
            || arg.starts_with("--server=")
            || arg.starts_with("--via=")
        {
            i += 1;
        } else {
            break;
        }
    }
    let Some(first) = args.get(i).map(String::as_str) else {
        return "command".into();
    };
    let second = args.get(i + 1).map(String::as_str);
    if first == "studio"
        && second == Some("cast")
        && let Some(third) = args.get(i + 2).map(String::as_str)
    {
        return format!("studio cast {third}");
    }
    if matches!(
        first,
        "studio"
            | "msg"
            | "repo-note"
            | "req"
            | "plan"
            | "report"
            | "ask"
            | "perms"
            | "permit"
            | "attention"
            | "task"
            | "stage"
            | "hollywood"
            | "card"
            | "design"
            | "server"
            | "skill"
    ) && let Some(sub) = second.filter(|s| !s.starts_with('-'))
    {
        return format!("{first} {sub}");
    }
    first.into()
}
