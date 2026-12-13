//! Pinned-cargo refusal and pre-allow checks for `hcard_outward_ask`.

use std::path::Path;

use backlot_model::state::actor_task;

use crate::guard_git::GitContext;
use crate::guard_machine::is_machine_role;
use crate::readonly_hook::pinned_cargo_refusal;
use crate::runners::cargo_pins;

use super::super::AskCallerCtx;
use super::env_home;

pub(super) fn pinned_refusal(
    cmd_line: &str,
    request_cwd: &Path,
    ctx: &GitContext<'_>,
    caller: &AskCallerCtx,
) -> Option<String> {
    if caller.readonly
        || caller.is_audit
        || !caller.role_verified
        || caller.is_machine
        || is_machine_role(ctx.env)
        || actor_task(&caller.role).is_none()
        || cargo_pins::from_checks(&caller.checks).is_none()
    {
        return None;
    }
    let payload = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": cmd_line },
        "cwd": request_cwd.to_string_lossy(),
    });
    if let Some(msg) = pinned_cargo_refusal(
        "claude",
        &payload,
        &crate::hook_cwd::HookCwd::Proven(request_cwd.to_path_buf()),
        ctx.env,
    ) {
        return Some(msg.to_string());
    }
    let work_area = ctx.work_area?;
    let home = env_home(ctx.env)?;
    let home_str = home.to_str()?;
    let toolchain = ctx.env.get("RUSTUP_TOOLCHAIN");
    let target_dir = ctx.env.get("CARGO_TARGET_DIR");
    let path = ctx.env.get("PATH");
    if !cargo_pins::is_any_pinned_cargo_shape(
        cmd_line,
        &caller.checks,
        home_str,
        toolchain,
        target_dir,
        path,
    ) {
        return None;
    }
    if !cargo_pins::inside_work_area(request_cwd, work_area) {
        return Some("pinned cargo command outside the actor work area".to_string());
    }
    if cargo_pins::pinned_cargo_path_selector(
        cmd_line,
        &caller.checks,
        home_str,
        toolchain,
        target_dir,
        path,
    ) {
        return Some("pinned cargo path or config selector".to_string());
    }
    if cargo_pins::is_plain_cargo_shape(cmd_line)
        && !cargo_pins::is_plain_pinned_command(
            cmd_line,
            &caller.checks,
            home_str,
            toolchain,
            target_dir,
            path,
        )
    {
        return Some("plain cargo without the pinned launch environment".to_string());
    }
    None
}

pub(super) fn is_pinned_pre_allowed(
    cmd_line: &str,
    request_cwd: &Path,
    ctx: &GitContext<'_>,
    caller: &AskCallerCtx,
    has_ro_hook: bool,
    home: Option<&Path>,
) -> bool {
    if caller.readonly
        || caller.is_audit
        || !caller.role_verified
        || caller.is_machine
        || is_machine_role(ctx.env)
        || actor_task(&caller.role).is_none()
        || !has_ro_hook
        || cargo_pins::from_checks(&caller.checks).is_none()
    {
        return false;
    }
    let Some(home_str) = home.and_then(|p| p.to_str()) else {
        return false;
    };
    if !ctx
        .work_area
        .is_some_and(|w| cargo_pins::inside_work_area(request_cwd, w))
    {
        return false;
    }
    cargo_pins::is_pinned_command(cmd_line, &caller.checks, home_str)
        || cargo_pins::is_plain_pinned_command(
            cmd_line,
            &caller.checks,
            home_str,
            ctx.env.get("RUSTUP_TOOLCHAIN"),
            ctx.env.get("CARGO_TARGET_DIR"),
            ctx.env.get("PATH"),
        )
}
