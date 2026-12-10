//! Guard re-evaluation and runner pre-allow rules for `hcard_outward_ask`.

use std::path::{Path, PathBuf};

use backlot_model::caps;
use backlot_model::event::{CheckDecl, PermitRecord};
use backlot_model::state::actor_task;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::guard_rules::GuardVerdict;
use crate::guard_shell::classify_command_line_with_ctx;
use crate::guard_shell_lex::split_shell_segments_checked;
use crate::hook_pi_deny::{check_hard_deny, declared_check_allows};
use crate::permit_auto::{covering_compound_shell_grants_in, covering_shell_grants_in};
use crate::permit_cmd::deepest_canonical;
use crate::readonly_cmd;
use crate::runners::{WORKTREE_DIAGNOSTICS, cline, pi_hook};

use super::AskCallerCtx;

#[path = "hcard_outward_ask_cargo.rs"]
mod cargo;

pub(super) fn full_guard_refusal(
    cmd_line: &str,
    request_cwd: &Path,
    ctx: &GitContext<'_>,
    caller: &AskCallerCtx,
) -> Option<String> {
    match classify_command_line_with_ctx(cmd_line, ctx).verdict {
        GuardVerdict::Allow => {}
        GuardVerdict::Refuse { rule, .. } => return Some(rule),
        GuardVerdict::Card { command, .. } => {
            return Some(format!("outward action inside shell expression: {command}"));
        }
        GuardVerdict::RemoteCard { command, .. } => {
            return Some(format!(
                "remote connection inside shell expression: {command}"
            ));
        }
    }
    if let Some(reason) = cargo::pinned_refusal(cmd_line, request_cwd, ctx, caller) {
        return Some(reason);
    }
    check_hard_deny(
        cmd_line,
        &caller.role,
        ctx.work_area,
        caller.studio_dir.as_deref(),
    )
    .err()
    .map(str::to_string)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn is_pre_allowed(
    cmd_line: &str,
    request_cwd: &Path,
    ctx: &GitContext<'_>,
    caller: &AskCallerCtx,
    runner: &str,
    ro_cmd: bool,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> bool {
    let ro = caller.readonly || caller.is_audit;
    let role_checks: &[CheckDecl] = if caller.role_verified {
        &caller.checks
    } else {
        &[]
    };
    if matches!(runner, "cline" | "omp") {
        let checks: Vec<CheckDecl> = if runner == "omp" {
            role_checks
                .iter()
                .filter(|c| !c.run.contains('"'))
                .cloned()
                .collect()
        } else {
            role_checks.to_vec()
        };
        let mut allow = cline::allow_commands_for(&caller.role, &checks, ro);
        if runner == "omp" {
            allow.extend(WORKTREE_DIAGNOSTICS.iter().map(|s| (*s).to_string()));
        }
        return single_seg_prefix_allows(cmd_line, &allow);
    }
    let has_ro_hook = matches!(runner, "agy" | "pi" | "devin" | "cursor" | "claude" | "cmd");
    let pinned =
        cargo::is_pinned_pre_allowed(cmd_line, request_cwd, ctx, caller, has_ro_hook, home);
    if (ro_cmd && has_ro_hook)
        || pinned
        || single_seg_prefix_allows(
            cmd_line,
            &role_static_allows(runner, &caller.role, role_checks, ro),
        )
    {
        return true;
    }
    if ro || !caller.role_verified || !caps::get(runner).is_none_or(|c| c.can_answer()) {
        return false;
    }
    if declared_check_allows(
        cmd_line,
        &caller.declared_checks,
        &caller.role,
        caller.readonly,
        caller.is_audit,
    ) {
        return true;
    }
    let grants: Vec<&PermitRecord> = caller.shell_permits.iter().collect();
    let compound_checks: &[String] = if caller.role_verified && !caller.is_machine {
        &caller.declared_checks
    } else {
        &[]
    };
    covering_shell_grants_in(&grants, cmd_line, ctx.policy, request_cwd, ctx.env).is_some()
        || covering_compound_shell_grants_in(
            &grants,
            cmd_line,
            &caller.role,
            caller.readonly,
            caller.is_audit,
            ctx.work_area,
            compound_checks,
            ctx.policy,
            request_cwd,
            roots,
            home,
            ctx.env,
        )
        .is_some()
}

fn role_static_allows(runner: &str, role: &str, checks: &[CheckDecl], ro: bool) -> Vec<String> {
    match runner {
        "pi" => pi_hook::allow_commands_for(role, checks, ro),
        "devin" => vec!["backlot".into()],
        "claude" | "cursor" | "cmd" => {
            let mut v = vec!["backlot".into()];
            if !ro && actor_task(role).is_some() {
                v.extend(["git add".into(), "git commit".into()]);
            }
            if !ro && role == "director" {
                v.push("git merge".into());
            }
            v.extend(WORKTREE_DIAGNOSTICS.iter().map(|s| (*s).to_string()));
            v
        }
        _ => Vec::new(),
    }
}

fn single_seg_prefix_allows(cmd_line: &str, allow: &[String]) -> bool {
    let Ok(p) = split_shell_segments_checked(cmd_line) else {
        return false;
    };
    if p.segments.len() != 1 || !p.nested.is_empty() || !p.heredocs.is_empty() || p.backgrounded {
        return false;
    }
    let trimmed = cmd_line.trim();
    allow.iter().any(|rule| {
        !rule.is_empty()
            && (trimmed == rule
                || trimmed
                    .strip_prefix(rule)
                    .is_some_and(|r| r.starts_with(char::is_whitespace)))
    })
}

pub(super) fn env_home(env: &Env) -> Option<PathBuf> {
    let raw = env
        .get("HOME")
        .map(str::to_owned)
        .or_else(|| std::env::var("HOME").ok())?;
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

pub(super) fn cmd_roots(
    request_cwd: &Path,
    ctx: &GitContext<'_>,
    caller: &AskCallerCtx,
) -> Vec<PathBuf> {
    let work = ctx.work_area.unwrap_or(request_cwd);
    let repo = ctx.repo_root.unwrap_or(work);
    let sdir = caller.studio_dir.as_deref().unwrap_or(work);
    let fallback = sdir.join("roles").join(&caller.role);
    let rdir = caller.role_dir.as_deref().unwrap_or(&fallback);
    let mut roots = readonly_cmd::roots(sdir, repo, rdir, work);
    for r in ctx.permit_roots {
        let canon = deepest_canonical(r);
        if canon.parent().is_some() && !roots.contains(&canon) {
            roots.push(canon);
        }
    }
    roots
}
