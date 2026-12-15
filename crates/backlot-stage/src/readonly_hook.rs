//! Pre-tool-hook integration for provably read-only shell commands.

use std::path::{Path, PathBuf};

#[path = "verify_allow.rs"]
pub(crate) mod verify_allow;

fn field<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

pub(crate) fn shell_command(runner: &str, payload: &serde_json::Value) -> Option<String> {
    if matches!(runner, "pi" | "omp") {
        if let Some(tc) = payload.get("tool_call") {
            if field(tc, "name") != Some("run_commands") {
                return None;
            }
            let cmds = tc
                .get("input")
                .and_then(|i| i.get("commands"))
                .and_then(|v| v.as_array())?;
            if cmds.len() != 1 {
                return None;
            }
            let cmd = cmds[0].as_str()?;
            return (!cmd.is_empty()).then(|| cmd.to_string());
        }
        if field(payload, "hook_event_name") != Some("PreToolUse") {
            return None;
        }
        return payload
            .get("tool_input")
            .or_else(|| payload.get("toolInput"))
            .and_then(|input| field(input, "command"))
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    if runner == "agy" {
        let tc = payload.get("toolCall")?;
        if field(tc, "name") != Some("run_command") {
            return None;
        }
        let args = tc.get("args")?;
        return args
            .get("CommandLine")
            .or_else(|| args.get("commandLine"))
            .or_else(|| args.get("command"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
    }
    if runner == "cursor" && field(payload, "hook_event_name") == Some("beforeShellExecution") {
        return field(payload, "command").map(str::to_string);
    }
    let event = field(payload, "hook_event_name").or_else(|| field(payload, "hookEventName"));
    let decision_event = if runner == "devin" {
        // Devin's public hook reference auto-approves at PermissionRequest;
        // PreToolUse is earlier than the permission decision there.
        Some("PermissionRequest")
    } else {
        Some("PreToolUse")
    };
    if event != decision_event {
        return None;
    }
    payload
        .get("tool_input")
        .or_else(|| payload.get("toolInput"))
        .and_then(|input| field(input, "command"))
        .map(str::to_string)
}

fn allow_json(runner: &str, reason: &str) -> Option<String> {
    let value = match runner {
        "agy" => serde_json::json!({"decision":"allow"}),
        "pi" | "omp" => serde_json::json!({"cancel":false}),
        "devin" => serde_json::json!({"decision":"approve","reason":reason}),
        "cursor" => {
            serde_json::json!({"permission":"allow","user_message":reason})
        }
        "claude" | "cmd" => serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "allow",
                "permissionDecisionReason": reason
            }
        }),
        _ => return None,
    };
    serde_json::to_string(&value).ok()
}

fn auto_line_reason(command: &str, cwd: &Path, runner: &str, ts_ms: u64, reason: &str) -> String {
    let clean = backlot_model::redact::redact_command(command);
    serde_json::to_string(&serde_json::json!({
        "ts_ms": ts_ms,
        "event": "PermitAutoAllow",
        "command": crate::hook::cut(&clean, 1800),
        "cwd": crate::hook::cut(&cwd.to_string_lossy(), 1800),
        "decision": "allow",
        "reason": reason,
        "runner": runner,
    }))
    .unwrap_or_default()
        + "\n"
}

pub(crate) fn auto_line(command: &str, cwd: &Path, runner: &str, ts_ms: u64) -> String {
    auto_line_reason(command, cwd, runner, ts_ms, "provably read-only command")
}

fn is_actor_role(env: &crate::cli::Env) -> bool {
    env.get("BACKLOT_ROLE")
        .is_some_and(|role| backlot_model::state::actor_task(role).is_some())
}

/// A narrow pinned-cargo command the runner's native prefix rule must not
/// allow: outside the actor work area, or carrying a path/config selector.
/// cmd's documented deny hook is reliable even though its allow hook is not,
/// so this refusal is the enforcement half of the narrow native rules.
pub(crate) fn pinned_cargo_refusal(
    runner: &str,
    payload: &serde_json::Value,
    hook_cwd: &crate::hook_cwd::HookCwd,
    env: &crate::cli::Env,
) -> Option<&'static str> {
    let command = shell_command(runner, payload)?;
    let info = crate::guard::load_studio_guard_info(env);
    if info.readonly
        || info.snapshot_error.is_some()
        || crate::guard_machine::is_machine_role(env)
        || !is_actor_role(env)
    {
        return None;
    }
    let studio_dir = crate::guard::studio_role_from_env(env)?.0;
    let work_area = info.work_area.clone()?;
    let home = env.get("HOME")?;
    let checks = crate::store::load_state(Path::new(&studio_dir))
        .ok()
        .and_then(|state| state.studio.map(|s| s.checks))?;
    crate::runners::cargo_pins::from_checks(&checks)?;
    let toolchain = env.get("RUSTUP_TOOLCHAIN");
    let target_dir = env.get("CARGO_TARGET_DIR");
    let path = env.get("PATH");
    if !crate::runners::cargo_pins::is_any_pinned_cargo_shape(
        &command, &checks, home, toolchain, target_dir, path,
    ) {
        return None;
    }
    let Some(cwd) = hook_cwd.as_proven() else {
        return Some("pinned cargo command without a proven working directory");
    };
    if !crate::runners::cargo_pins::inside_work_area(cwd, &work_area) {
        return Some("pinned cargo command outside the actor work area");
    }
    if crate::runners::cargo_pins::pinned_cargo_path_selector(
        &command, &checks, home, toolchain, target_dir, path,
    ) {
        return Some("pinned cargo path or config selector");
    }
    if crate::runners::cargo_pins::is_plain_cargo_shape(&command)
        && !crate::runners::cargo_pins::is_plain_pinned_command(
            &command, &checks, home, toolchain, target_dir, path,
        )
    {
        return Some("plain cargo without the pinned launch environment");
    }
    None
}

/// Assess one pre-tool payload. Guards classify first; only a plain
/// guard-allow proceeds to the read-only classifier. Unit tests resolve
/// the cwd from the payload alone; production callers pass the same
/// [`crate::hook_cwd::HookCwd`] they classified the command with.
#[cfg(test)]
pub(crate) fn decision(
    runner: &str,
    payload: &serde_json::Value,
    env: &crate::cli::Env,
    ts_ms: u64,
) -> Option<(String, String)> {
    let hook_cwd = crate::hook_cwd::effective_hook_cwd(payload, Path::new("."));
    decision_at(runner, payload, &hook_cwd, env, ts_ms)
}

pub(crate) fn decision_at(
    runner: &str,
    payload: &serde_json::Value,
    hook_cwd: &crate::hook_cwd::HookCwd,
    env: &crate::cli::Env,
    ts_ms: u64,
) -> Option<(String, String)> {
    let command = shell_command(runner, payload)?;
    let cwd = hook_cwd.as_proven()?;
    let info = crate::guard::load_studio_guard_info(env);
    if info.snapshot_error.is_some() {
        return None;
    }
    let is_machine = crate::guard_machine::is_machine_role(env);
    let studio_dir = if is_machine {
        crate::guard_machine::machine_base_from_env(env, info.role_dir.as_deref())
            .or_else(|| info.work_area.clone())?
    } else {
        crate::guard::studio_role_from_env(env)?.0
    };
    let work_area = info.work_area.clone()?;
    let role_dir = info.role_dir.clone()?;
    let ctx = crate::guard_git::GitContext::from_info(&info, &info.policy, cwd, env);
    if !matches!(
        crate::guard_shell::classify_command_line_with_ctx(&command, &ctx).verdict,
        crate::guard_rules::GuardVerdict::Allow
    ) {
        return None;
    }
    let home = env.get("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let state_cell: std::cell::OnceCell<Option<backlot_model::state::StudioState>> =
        std::cell::OnceCell::new();
    let load_studio_state = || -> Option<&backlot_model::state::StudioState> {
        if is_machine {
            return None;
        }
        state_cell
            .get_or_init(|| crate::store::load_state(Path::new(&studio_dir)).ok())
            .as_ref()
    };
    // The pinned cargo shape is not read-only (compilation writes the pinned
    // target cache), but it is a narrow studio-declared build invocation.
    // It is auto-allowed only in the role's own work area; wrappers, other
    // env assignments, chaining and cargo verbs outside fmt/test/clippy stay
    // on the runner's normal permission path.
    if !info.readonly
        && !is_machine
        && is_actor_role(env)
        && let Some(home) = home.as_deref().and_then(|h| h.to_str())
        && crate::runners::cargo_pins::inside_work_area(cwd, &work_area)
        && let Some(checks) = load_studio_state()
            .and_then(|state| state.studio.as_ref())
            .map(|s| &s.checks)
        && (crate::runners::cargo_pins::is_pinned_command(&command, checks, home)
            || crate::runners::cargo_pins::is_plain_pinned_command(
                &command,
                checks,
                home,
                env.get("RUSTUP_TOOLCHAIN"),
                env.get("CARGO_TARGET_DIR"),
                env.get("PATH"),
            ))
    {
        let reason = "studio-pinned cargo command";
        return Some((
            allow_json(runner, reason)?,
            auto_line_reason(&command, cwd, runner, ts_ms, reason),
        ));
    }
    if !info.readonly
        && !info.is_audit
        && info.role_verified
        && (is_actor_role(env) || env.get("BACKLOT_ROLE") == Some("director"))
        && crate::runners::cargo_pins::inside_work_area(cwd, &work_area)
        && crate::runners::uv_pins::is_pinned_command(
            &command,
            &info.declared_checks,
            cwd,
            &work_area,
            home.as_deref(),
        )
    {
        let reason = "studio-pinned uv command";
        return Some((
            allow_json(runner, reason)?,
            auto_line_reason(&command, cwd, runner, ts_ms, reason),
        ));
    }
    let repo = info.repo_root.unwrap_or_else(|| PathBuf::from(&studio_dir));
    let mut roots = crate::readonly_cmd::roots(&studio_dir, &repo, &role_dir, &work_area);
    for r in info.permit_roots.iter().chain(info.readonly_roots.iter()) {
        let canon = crate::permit_cmd::deepest_canonical(r);
        if canon.parent().is_some() && !roots.contains(&canon) {
            roots.push(canon);
        }
    }
    if crate::readonly_cmd::check_command(&command, cwd, &roots, home.as_deref()).is_ok() {
        return Some((
            allow_json(runner, "provably read-only command")?,
            auto_line(&command, cwd, runner, ts_ms),
        ));
    }
    if info.verify_auto_allow && verify_allow::is_allowed(&command, cwd, &work_area, info.readonly)
    {
        let reason = "opt-in verify command";
        return Some((
            allow_json(runner, reason)?,
            auto_line_reason(&command, cwd, runner, ts_ms, reason),
        ));
    }
    None
}
