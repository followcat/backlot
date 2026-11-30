//! Run one backlot command through a remote hc endpoint: locate the
//! remote binary, execute it in the endpoint's session, and report its
//! waited output. `studio delete` and the forwarded remote reads share
//! this path so transport behavior stays identical.

use std::ffi::OsStr;

use hc_proto::endpoint::Endpoint;
use hc_proto::terminal::{RunParams, TerminalParams};

use crate::args::Common;
use crate::cli::{Env, Fail};
use crate::link;

/// Placeholder a caller can put after `--session`; the endpoint's
/// remote session always replaces it before the shell line is built.
pub(crate) const ENDPOINT_SESSION: &str = "<endpoint-session>";

/// Run `backlot <args>` on `target`. Every caller-supplied `--session`
/// value is replaced by the endpoint's remote session; when no session
/// flag is present one is appended. Output and refusal behavior match
/// the original `studio delete --remote` implementation.
pub(crate) async fn run_backlot(
    env: &Env,
    common: &Common,
    target: &str,
    args: &[String],
) -> Result<String, Fail> {
    let link = link::connect(env, common.session.as_deref().map(OsStr::new), Some(target)).await?;
    let remote_session = match &link.endpoint {
        Endpoint::Remote(r) => r.session.clone(),
        Endpoint::Local(l) => l.session.clone(),
    };
    let args = with_remote_session(args, &remote_session);
    let context = command_context(&args);
    let quoted_args = args
        .iter()
        .map(|a| sh_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let line = format!(
        "b=$(command -v backlot 2>/dev/null); \
         [ -n \"$b\" ] || {{ s=${{SHELL:-/bin/sh}}; \
         b=$(if command -v timeout >/dev/null 2>&1; then timeout 3 \"$s\" -lc 'command -v backlot' </dev/null 2>/dev/null; \
         else \"$s\" -lc 'command -v backlot' </dev/null 2>/dev/null; fi | tail -n 1); }}; \
         [ -n \"$b\" ] || [ ! -x \"$HOME/.local/bin/backlot\" ] || b=\"$HOME/.local/bin/backlot\"; \
         [ -n \"$b\" ] || {{ printf 'backlot is not installed on %s\\n' {} >&2; exit 127; }}; \
         exec \"$b\" {quoted_args}",
        sh_quote(target),
    );
    let res = link
        .client
        .terminal_run(RunParams {
            line: Some(line),
            wait: true,
            rm: true,
            no_parent: true,
            no_notify: true,
            timeout: Some(30.0),
            ..Default::default()
        })
        .await
        .map_err(|e| Fail::refused(format!("remote {context} failed: {e}")))?;
    let _ = link
        .client
        .terminal_rm(TerminalParams {
            terminal: res.terminal.address.clone(),
            caller: None,
        })
        .await;
    let output = res.output.unwrap_or_default();
    let ended = res.wait.as_ref().is_some_and(|w| w.ended);
    let code = res
        .wait
        .as_ref()
        .and_then(|w| w.exit_code)
        .or(res.terminal.exit_code);
    if !ended {
        return Err(Fail::refused(format!("remote {context} timed out")));
    }
    if code == Some(0) {
        return Ok(output.trim_end_matches('\n').to_string());
    }
    let msg = output.trim();
    Err(Fail::refused(if msg.is_empty() {
        format!("remote {context} exited with code {:?}", code)
    } else {
        msg.to_string()
    }))
}

fn with_remote_session(args: &[String], remote_session: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len() + 2);
    let mut seen = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--session" {
            seen = true;
            out.push("--session".to_string());
            out.push(remote_session.to_string());
            i += 2;
        } else if arg.starts_with("--session=") {
            seen = true;
            out.push(format!("--session={remote_session}"));
            i += 1;
        } else {
            out.push(arg.clone());
            i += 1;
        }
    }
    if !seen {
        out.push("--session".to_string());
        out.push(remote_session.to_string());
    }
    out
}

fn command_context(args: &[String]) -> String {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if matches!(arg, "--session" | "--studio" | "--task") {
            i += 2;
        } else if arg.starts_with("--session=")
            || arg.starts_with("--studio=")
            || arg.starts_with("--task=")
        {
            i += 1;
        } else {
            break;
        }
    }
    let first = args.get(i).map(String::as_str).unwrap_or("command");
    let second = args.get(i + 1).map(String::as_str);
    match (first, second) {
        ("studio", Some("cast")) if args.get(i + 2).map(String::as_str) == Some("show") => {
            "studio cast show".into()
        }
        ("studio", Some(sub)) | ("msg", Some(sub)) => format!("{first} {sub}"),
        _ => first.into(),
    }
}

fn sh_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}
