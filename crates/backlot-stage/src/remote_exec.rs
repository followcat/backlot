//! Run one backlot command through a remote hc endpoint: locate the
//! remote binary, execute it in the endpoint's session, and report its
//! waited output. `studio delete` and the forwarded remote reads share
//! this path so forwarding and cleanup stay consistent.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hc_proto::client::Client;
use hc_proto::endpoint::Endpoint;
use hc_proto::terminal::{ListParams, RunParams, TerminalParams};

use crate::args::Common;
use crate::cli::{Env, Fail};
use crate::link;

const EXEC_LABEL: &str = "backlot.remote-exec";
static NEXT_EXEC: AtomicU64 = AtomicU64::new(0);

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
    let token = exec_token();
    let res = match link
        .client
        .terminal_run(RunParams {
            line: Some(line),
            wait: true,
            no_parent: true,
            no_notify: true,
            timeout: Some(30.0),
            labels: BTreeMap::from([(EXEC_LABEL.to_string(), token.clone())]),
            ..Default::default()
        })
        .await
    {
        Ok(res) => res,
        Err(e) => {
            cleanup_marked(&link.client, &token).await;
            return Err(Fail::refused(format!("remote {context} failed: {e}")));
        }
    };
    let output = res.output.unwrap_or_default();
    let ended = res.wait.as_ref().is_some_and(|w| w.ended);
    let code = res
        .wait
        .as_ref()
        .and_then(|w| w.exit_code)
        .or(res.terminal.exit_code);
    cleanup_terminal(&link.client, &res.terminal.address, !ended).await;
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

fn exec_token() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!(
        "{}-{}-{}",
        std::process::id(),
        ms,
        NEXT_EXEC.fetch_add(1, Ordering::Relaxed)
    )
}

/// Remove one run terminal. A timed-out program is killed first and
/// given a short chance to reach `finished`; removal itself stays
/// best-effort, exactly like the rest of the remote control path.
async fn cleanup_terminal(client: &Client, terminal: &str, kill: bool) {
    if kill {
        let _ = client
            .terminal_kill(TerminalParams {
                terminal: terminal.to_string(),
                caller: None,
            })
            .await;
        for _ in 0..10 {
            match client
                .terminal_get(TerminalParams {
                    terminal: terminal.to_string(),
                    caller: None,
                })
                .await
            {
                Ok(t) if t.state != "finished" => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                _ => break,
            }
        }
    }
    let _ = client
        .terminal_rm(TerminalParams {
            terminal: terminal.to_string(),
            caller: None,
        })
        .await;
}

/// `terminal.run` errors before its result do not carry an address.
/// The unique run label lets us find and clean a terminal when the
/// core started it and only the wait/read reply failed.
async fn cleanup_marked(client: &Client, token: &str) {
    let labels = BTreeMap::from([(EXEC_LABEL.to_string(), token.to_string())]);
    let Ok(list) = client.terminal_list(ListParams { all: true, labels }).await else {
        return;
    };
    for terminal in list.terminals {
        cleanup_terminal(client, &terminal.address, terminal.state != "finished").await;
    }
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
