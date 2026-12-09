//! `backlot hook pi` / `backlot hook --runner pi` pre-tool classifier.
//! Routes pi `bash` calls through backlot's guard ledger and read-only
//! classifier, failing closed on malformed payloads or ungranted paths.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use backlot_model::event::PushPolicy;

use crate::hook::{
    STDIN_CAP, append, classify_line_for_hook, cline_deny_json, file_arg, in_role_env, payload_cwd,
    worktree_arg,
};

const PI_ALLOW_JSON: &str = r#"{"cancel":false}"#;

fn write_json(stdout: &mut impl Write, line: &str) -> ExitCode {
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
    ExitCode::SUCCESS
}

fn deny(stdout: &mut impl Write, reason: &str) -> ExitCode {
    write_json(stdout, &cline_deny_json(reason))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn handle_role_mode(
    cmd: &str,
    eff_cwd: &Path,
    args: &[String],
    payload: &serde_json::Value,
    env: &crate::cli::Env,
    stdout: &mut impl Write,
) -> ExitCode {
    let info = crate::guard::load_studio_guard_info(env);
    if let Some(r) = classify_line_for_hook(cmd, &info, env, eff_cwd) {
        let stop_rule = crate::guard::record_verdict_with_hosts_counted(
            env,
            &r.cwd,
            &r.command,
            &r.argv,
            Some(&r.rule),
            r.disposition,
            &r.hosts,
        )
        .ok()
        .flatten();
        let reason = crate::refusal_help::append_loop_stop(r.reason, stop_rule.as_deref());
        return deny(stdout, &reason);
    }
    if let Some(err) = info.snapshot_error.as_deref() {
        return deny(
            stdout,
            &format!("refused by backlot ({err}): blocked until guard snapshot is valid"),
        );
    }
    if let Some(reason) = crate::readonly_hook::pinned_cargo_refusal("pi", payload, env) {
        return deny(stdout, reason);
    }
    if crate::guard_shell::line_is_remote_only(cmd) {
        return write_json(stdout, PI_ALLOW_JSON);
    }
    let ts_ms = now_ms();
    if let Some((json, auto_line)) = crate::readonly_hook::decision("pi", payload, env, ts_ms) {
        if let Some(file) = file_arg(args) {
            append(&file, &auto_line);
        }
        return write_json(stdout, &json);
    }
    deny(
        stdout,
        "refused by backlot: command is not proven read-only inside allowed roots",
    )
}

fn handle_standalone_mode(
    cmd: &str,
    eff_cwd: &Path,
    args: &[String],
    env: &crate::cli::Env,
    stdout: &mut impl Write,
) -> ExitCode {
    let Some(wt) = worktree_arg(args) else {
        return deny(stdout, "pi hook requires --worktree outside a studio role");
    };
    if wt.as_os_str().is_empty() || !wt.is_absolute() || wt.parent().is_none() {
        return deny(
            stdout,
            "pi hook --worktree must be a non-root absolute path",
        );
    }
    let canon_wt = crate::permit_cmd::deepest_canonical(&wt);
    if canon_wt.parent().is_none() {
        return deny(
            stdout,
            "pi hook --worktree cannot resolve to filesystem root",
        );
    }
    let verdict =
        crate::guard_shell::classify_command_line(cmd, &PushPolicy::default(), eff_cwd, env);
    if !matches!(verdict, crate::guard_rules::GuardVerdict::Allow) {
        return deny(
            stdout,
            "refused by backlot: command rejected by shell guard",
        );
    }
    let home = env.get("HOME").filter(|h| !h.is_empty()).map(Path::new);
    if let Err(reason) =
        crate::readonly_cmd::check_command(cmd, eff_cwd, std::slice::from_ref(&canon_wt), home)
    {
        return deny(stdout, &format!("refused by backlot: {reason}"));
    }
    if let Some(file) = file_arg(args) {
        let auto_line = crate::readonly_hook::auto_line(cmd, eff_cwd, "pi", now_ms());
        append(&file, &auto_line);
    }
    write_json(stdout, PI_ALLOW_JSON)
}

/// Handle `backlot hook pi` / `backlot hook --runner pi`. Always fails closed
/// with valid Cline/pi JSON (`{"cancel":true,"errorMessage":...}`).
pub(crate) fn handle_pi_pre_tool(
    args: &[String],
    env: &crate::cli::Env,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> ExitCode {
    let mut buf = Vec::new();
    if stdin.take(STDIN_CAP).read_to_end(&mut buf).is_err() {
        return deny(stdout, "failed to read pi hook payload");
    }
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&buf) else {
        return deny(stdout, "invalid pi hook JSON payload");
    };
    let Some(cmd) = crate::readonly_hook::shell_command("pi", &payload) else {
        return deny(
            stdout,
            "pi hook expected a single non-empty run_commands entry",
        );
    };
    if cmd.contains('\0') {
        return deny(stdout, "pi hook rejected embedded NUL byte");
    }
    let Some(cwd_raw) = payload_cwd(&payload)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return deny(stdout, "pi hook payload missing cwd");
    };
    let eff_cwd = PathBuf::from(cwd_raw);
    if !eff_cwd.is_absolute() {
        return deny(stdout, "pi hook payload cwd must be absolute");
    }
    if env.get("BACKLOT_ROLE") == Some("hollywood") {
        return deny(
            stdout,
            "hollywood role only permits declared setup commands",
        );
    }
    if in_role_env(env) {
        handle_role_mode(&cmd, &eff_cwd, args, &payload, env, stdout)
    } else {
        handle_standalone_mode(&cmd, &eff_cwd, args, env, stdout)
    }
}
