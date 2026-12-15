//! `backlot hook pi` / `backlot hook --runner pi` pre-tool classifier.
//! Routes pi `bash` calls through backlot's guard ledger and read-only
//! classifier, failing closed on malformed payloads or ungranted paths.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use backlot_model::event::{EventKind, PermitRecord, PushPolicy};

use crate::hook::{STDIN_CAP, append, classify_line_for_hook, file_arg, in_role_env, worktree_arg};

#[path = "hook_pi_allow.rs"]
mod allow;

const PI_ALLOW_JSON: &str = r#"{"decision":"allow","cancel":false}"#;

fn write_json(stdout: &mut impl Write, line: &str) -> ExitCode {
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
    ExitCode::SUCCESS
}

fn deny(stdout: &mut impl Write, reason: &str) -> ExitCode {
    let json = serde_json::json!({
        "decision": "deny",
        "cancel": true,
        "errorMessage": reason,
    })
    .to_string();
    write_json(stdout, &json)
}

fn ask(stdout: &mut impl Write, reason: &str) -> ExitCode {
    let json = serde_json::json!({
        "decision": "ask",
        "cancel": true,
        "reason": reason,
    })
    .to_string();
    write_json(stdout, &json)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn has_readonly_flag(args: &[String]) -> bool {
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(arg.as_str(), "--runner" | "--file" | "--worktree") {
            skip_next = true;
            continue;
        }
        if arg == "--readonly" {
            return true;
        }
    }
    false
}

fn allow_with_log(
    runner: &str,
    args: &[String],
    cmd: &str,
    eff_cwd: &Path,
    ts_ms: u64,
    stdout: &mut impl Write,
) -> ExitCode {
    if let Some(file) = file_arg(args) {
        let auto_line = crate::readonly_hook::auto_line(cmd, eff_cwd, runner, ts_ms);
        append(&file, &auto_line);
    }
    write_json(stdout, PI_ALLOW_JSON)
}

fn role_state_dir(env: &crate::cli::Env, info: &crate::guard::StudioGuardInfo) -> Option<PathBuf> {
    if crate::guard_machine::is_machine_role(env) {
        return crate::guard_machine::machine_base_from_env(env, info.role_dir.as_deref());
    }
    if let Some((sdir, _)) = crate::guard::studio_role_from_env(env) {
        return Some(sdir);
    }
    env.get("BACKLOT_STATE_DIR")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            info.role_dir
                .as_deref()
                .and_then(|rd| rd.parent()?.parent())
                .map(Path::to_path_buf)
        })
}

fn role_roots(
    eff_cwd: &Path,
    info: &crate::guard::StudioGuardInfo,
    role_str: &str,
    state_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let work = info.work_area.as_deref().unwrap_or(eff_cwd);
    let repo = info.repo_root.as_deref().unwrap_or(work);
    let sdir = state_dir.unwrap_or(work);
    let fallback = sdir.join("roles").join(role_str);
    let rdir = info.role_dir.as_deref().unwrap_or(&fallback);
    let mut roots = crate::readonly_cmd::roots(sdir, repo, rdir, work);
    for r in info.permit_roots.iter().chain(info.readonly_roots.iter()) {
        let canon = crate::permit_cmd::deepest_canonical(r);
        if canon.parent().is_some() && !roots.contains(&canon) {
            roots.push(canon);
        }
    }
    roots
}

#[allow(clippy::too_many_arguments)]
fn try_shell_permit_allow(
    runner: &str,
    cmd: &str,
    eff_cwd: &Path,
    args: &[String],
    info: &crate::guard::StudioGuardInfo,
    role_verified: bool,
    role_str: &str,
    effective_ro: bool,
    state_dir: Option<&Path>,
    env: &crate::cli::Env,
    ts_ms: u64,
    stdout: &mut impl Write,
) -> Option<ExitCode> {
    if !role_verified || effective_ro || info.is_audit || info.shell_permits.is_empty() {
        return None;
    }
    let grants: Vec<&PermitRecord> = info.shell_permits.iter().collect();
    let roots = role_roots(eff_cwd, info, role_str, state_dir);
    let home = env.get("HOME").filter(|h| !h.is_empty()).map(Path::new);
    let used_grants = crate::permit_auto::covering_compound_shell_grants_in(
        &grants,
        cmd,
        role_str,
        effective_ro,
        info.is_audit,
        info.work_area.as_deref(),
        &info.declared_checks,
        &info.policy,
        eff_cwd,
        &roots,
        home,
        env,
    )?;
    let any_gated = used_grants.iter().any(|id| {
        info.shell_permits
            .iter()
            .find(|p| p.id == *id)
            .is_some_and(PermitRecord::is_counted_or_gated)
    });
    if crate::guard_machine::is_machine_role(env) {
        // Counted / fix-gated permits must be enforced against the authoritative
        // hub ledger; fail closed instead of silently bypassing counters offline.
        if any_gated {
            return None;
        }
        return Some(allow_with_log(runner, args, cmd, eff_cwd, ts_ms, stdout));
    }
    if let Some((sdir, role_key)) = crate::guard::studio_role_from_env(env)
        && sdir.join("events.jsonl").is_file()
    {
        if any_gated {
            let Ok(state) = crate::store::load_state(&sdir) else {
                return Some(deny(
                    stdout,
                    "refused by backlot: unable to load studio state to verify counted/retry-gated permit",
                ));
            };
            if let Err(reason) = crate::permit_auto::check_permit_gates(
                &sdir,
                &state,
                &role_key,
                &used_grants,
                info.work_area.as_deref(),
            ) {
                return Some(deny(stdout, &format!("refused by backlot: {reason}")));
            }
        }
        let rec = crate::act::record(
            &sdir,
            EventKind::PermitUsed {
                grants: used_grants,
                role: role_key,
            },
        );
        if any_gated && let Err(err) = rec {
            return Some(deny(
                stdout,
                &format!("refused by backlot: {}", err.message()),
            ));
        }
    } else if any_gated {
        return Some(deny(
            stdout,
            "refused by backlot: counted/retry-gated permit requires a studio ledger",
        ));
    }
    Some(allow_with_log(runner, args, cmd, eff_cwd, ts_ms, stdout))
}

#[allow(clippy::too_many_arguments)]
fn handle_role_mode(
    runner: &str,
    cmd: &str,
    eff_cwd: &Path,
    hook_cwd: &crate::hook_cwd::HookCwd,
    args: &[String],
    payload: &serde_json::Value,
    env: &crate::cli::Env,
    stdout: &mut impl Write,
) -> ExitCode {
    let info = crate::guard::load_studio_guard_info(env);
    if let Some(err) = info.snapshot_error.as_deref() {
        return deny(
            stdout,
            &format!("refused by backlot ({err}): blocked until guard snapshot is valid"),
        );
    }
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
    if let Err(err) = crate::guard_shell_lex::split_shell_segments_checked(cmd) {
        return deny(
            stdout,
            &format!("refused by backlot: shell command rejected ({err})"),
        );
    }
    if let Some(reason) = crate::readonly_hook::pinned_cargo_refusal(runner, payload, hook_cwd, env)
    {
        return deny(stdout, reason);
    }
    let role_str = info
        .role
        .as_deref()
        .or_else(|| {
            env.get("BACKLOT_ROLE")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("");
    let state_dir = role_state_dir(env, &info);
    if let Err(reason) = crate::hook_pi_deny::check_hard_deny_in_cwd_with_protected(
        cmd,
        role_str,
        Some(eff_cwd),
        info.work_area.as_deref(),
        state_dir.as_deref(),
        &info.protected_paths,
    ) {
        return deny(stdout, reason);
    }
    let effective_ro = has_readonly_flag(args) || info.readonly;
    let role_verified = info.role_verified && info.runner.is_some();
    let ts_ms = now_ms();
    if !effective_ro
        && !info.is_audit
        && role_verified
        && crate::guard_shell::line_is_remote_only(cmd)
    {
        return allow_with_log(runner, args, cmd, eff_cwd, ts_ms, stdout);
    }
    let bare_gt_amp_write = crate::hook_pi_deny_redirs::has_bare_gt_amp_file_target(cmd);
    if !bare_gt_amp_write
        && let Some((_json, auto_line)) =
            crate::readonly_hook::decision_at(runner, payload, hook_cwd, env, ts_ms)
    {
        if let Some(file) = file_arg(args) {
            append(&file, &auto_line);
        }
        return write_json(stdout, PI_ALLOW_JSON);
    }
    if role_verified
        && crate::hook_pi_deny::declared_check_allows(
            cmd,
            &info.declared_checks,
            role_str,
            effective_ro,
            info.is_audit,
        )
    {
        return allow_with_log(runner, args, cmd, eff_cwd, ts_ms, stdout);
    }
    if let Some(code) = try_shell_permit_allow(
        runner,
        cmd,
        eff_cwd,
        args,
        &info,
        role_verified,
        role_str,
        effective_ro,
        state_dir.as_deref(),
        env,
        ts_ms,
        stdout,
    ) {
        return code;
    }
    // Verified studio roles must be able to run their own `backlot` protocol
    // commands without interactive prompts: readonly/audit roles keep a narrow
    // verdict/message/read surface, while writable studio roles get routine
    // protocol verbs (never person-only admin/approval verbs, cross-studio
    // flags, file-write redirects, chained commands, or substitutions).
    let own_studio = env
        .get("BACKLOT_STUDIO")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if role_verified
        && role_str != backlot_model::hollywood::HOLLYWOOD
        && crate::readonly_cmd::backlot_role_protocol_verb(
            cmd,
            role_str,
            effective_ro,
            info.is_audit,
            own_studio,
        )
        .is_some()
    {
        return allow_with_log(runner, args, cmd, eff_cwd, ts_ms, stdout);
    }
    if effective_ro
        || !role_verified
        || info.is_audit
        || role_str == backlot_model::hollywood::HOLLYWOOD
    {
        return deny(
            stdout,
            "refused by backlot: command is not proven read-only inside allowed roots",
        );
    }
    if let Some(work_area) = info.work_area.as_deref() {
        let roots = role_roots(eff_cwd, &info, role_str, state_dir.as_deref());
        let fallback_role_dir = state_dir.as_deref().map(|s| s.join("roles").join(role_str));
        let rdir = info.role_dir.as_deref().or(fallback_role_dir.as_deref());
        let home = env.get("HOME").filter(|h| !h.is_empty()).map(Path::new);
        if allow::should_auto_allow_role_cmd_with_checks(
            cmd,
            eff_cwd,
            work_area,
            info.repo_root.as_deref(),
            role_str,
            rdir,
            &roots,
            home,
            &info.declared_checks,
        ) {
            return allow_with_log(runner, args, cmd, eff_cwd, ts_ms, stdout);
        }
    }
    ask(
        stdout,
        &format!(
            "Command requires interactive permission prompt: {}",
            backlot_model::redact::redact_command(cmd)
        ),
    )
}

fn handle_standalone_mode(
    runner: &str,
    cmd: &str,
    eff_cwd: &Path,
    args: &[String],
    env: &crate::cli::Env,
    stdout: &mut impl Write,
) -> ExitCode {
    let Some(wt) = worktree_arg(args) else {
        return deny(
            stdout,
            &format!("{runner} hook requires --worktree outside a studio role"),
        );
    };
    if wt.as_os_str().is_empty() || !wt.is_absolute() || wt.parent().is_none() {
        return deny(
            stdout,
            &format!("{runner} hook --worktree must be a non-root absolute path"),
        );
    }
    let canon_wt = crate::permit_cmd::deepest_canonical(&wt);
    if canon_wt.parent().is_none() {
        return deny(
            stdout,
            &format!("{runner} hook --worktree cannot resolve to filesystem root"),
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
    allow_with_log(runner, args, cmd, eff_cwd, now_ms(), stdout)
}

/// Handle `backlot hook pi|omp` / `backlot hook --runner pi|omp`. Always fails
/// closed with valid 3-verdict JSON (`allow` / `ask` with `cancel:true` / `deny`).
pub(crate) fn handle_pi_pre_tool(
    runner: &str,
    args: &[String],
    env: &crate::cli::Env,
    cwd: &Path,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> ExitCode {
    let mut buf = Vec::new();
    if stdin.take(STDIN_CAP + 1).read_to_end(&mut buf).is_err() {
        return deny(stdout, &format!("failed to read {runner} hook payload"));
    }
    if buf.len() as u64 > STDIN_CAP {
        return deny(stdout, &format!("{runner} hook payload exceeds size limit"));
    }
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&buf) else {
        return deny(stdout, &format!("invalid {runner} hook JSON payload"));
    };
    // Handle `editor` tool protected-path checks when invoked from `pi-hook.sh`
    // / `omp-hook.sh` / `cline_hook` for an existing file or studio artifact.
    if payload
        .get("tool_call")
        .and_then(|tc| tc.get("name"))
        .and_then(|n| n.as_str())
        == Some("editor")
    {
        let Some(raw_path) = payload
            .get("tool_call")
            .and_then(|tc| tc.get("input"))
            .and_then(|i| i.get("path"))
            .and_then(|p| p.as_str())
            .filter(|s| !s.is_empty() && !s.contains('\0'))
        else {
            return deny(stdout, &format!("{runner} hook expected an editor path"));
        };
        let hook_cwd = crate::hook_cwd::effective_hook_cwd(&payload, cwd);
        let Some(eff_cwd) = hook_cwd.as_proven() else {
            return deny(stdout, crate::hook_cwd::CWD_UNPROVEN_REASON);
        };
        if in_role_env(env) {
            let info = crate::guard::load_studio_guard_info(env);
            if let Some(err) = info.snapshot_error.as_deref() {
                return deny(
                    stdout,
                    &format!("refused by backlot ({err}): blocked until guard snapshot is valid"),
                );
            }
            let state_dir = role_state_dir(env, &info);
            if let Err(reason) = crate::protected_guard::check_editor_path(
                raw_path,
                eff_cwd,
                info.work_area.as_deref(),
                state_dir.as_deref(),
                &info.protected_paths,
            ) {
                return deny(stdout, &format!("refused by backlot: {reason}"));
            }
        }
        return write_json(stdout, PI_ALLOW_JSON);
    }
    let Some(cmd) =
        crate::readonly_hook::shell_command(runner, &payload).filter(|s| !s.trim().is_empty())
    else {
        return deny(
            stdout,
            &format!("{runner} hook expected a single non-empty run_commands entry"),
        );
    };
    if cmd.contains('\0') {
        return deny(stdout, &format!("{runner} hook rejected embedded NUL byte"));
    }
    let hook_cwd = crate::hook_cwd::effective_hook_cwd(&payload, cwd);
    let Some(eff_cwd) = hook_cwd.as_proven() else {
        return deny(stdout, crate::hook_cwd::CWD_UNPROVEN_REASON);
    };
    let role_env = env.get("BACKLOT_ROLE").map(str::trim).unwrap_or("");
    if role_env == backlot_model::hollywood::HOLLYWOOD {
        return deny(
            stdout,
            "hollywood role only permits declared setup commands",
        );
    }
    if in_role_env(env) {
        return handle_role_mode(
            runner, &cmd, eff_cwd, &hook_cwd, args, &payload, env, stdout,
        );
    }
    if !role_env.is_empty() {
        return deny(
            stdout,
            "refused by backlot: incomplete role environment for BACKLOT_ROLE",
        );
    }
    handle_standalone_mode(runner, &cmd, eff_cwd, args, env, stdout)
}
