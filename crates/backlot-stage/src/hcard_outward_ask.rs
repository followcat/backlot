//! Diagnosis and pre-allow checks when `backlot ask --run` classifies a
//! command as `GuardVerdict::Allow` rather than an outward `git`/`gh` action.

use std::path::{Path, PathBuf};

use backlot_model::caps;
use backlot_model::event::{CheckDecl, PermitKind, PermitRecord};
use backlot_model::guard_snapshot::GuardSnapshot;
use backlot_model::state::{StudioState, actor_task};

use crate::cli::{Env, Fail};
use crate::guard::StudioGuardInfo;
use crate::guard_git::GitContext;
use crate::permit_auto::join_segment_shell;
use crate::readonly_cmd;

#[path = "hcard_outward_ask_rules.rs"]
mod rules;

pub(crate) struct AskCallerCtx {
    pub(super) role: String,
    runner: Option<String>,
    pub(super) role_verified: bool,
    pub(super) is_machine: bool,
    pub(super) readonly: bool,
    pub(super) is_audit: bool,
    pub(super) studio_dir: Option<PathBuf>,
    role_dir: Option<PathBuf>,
    pub(super) checks: Vec<CheckDecl>,
    pub(super) declared_checks: Vec<String>,
    pub(super) shell_permits: Vec<PermitRecord>,
}

fn gate<T: Clone>(ok: bool, items: &[T]) -> Vec<T> {
    if ok { items.to_vec() } else { Vec::new() }
}

pub(crate) fn hub_caller_ctx(
    sdir: &Path,
    state: &StudioState,
    role: &str,
    task: Option<&str>,
    role_dir: Option<&Path>,
    is_machine: bool,
) -> AskCallerCtx {
    let actor = state.role_actor(role);
    let role_verified = actor.is_some();
    let ro = actor
        .as_ref()
        .is_some_and(|a| a.permission_profile == "readonly");
    let eff_task = actor_task(role).or(task);
    let is_audit = eff_task.is_some_and(|t| {
        state
            .tasks
            .get(t)
            .is_some_and(|tk| tk.is_readonly_or_audit())
    });
    let checks = gate(
        role_verified,
        state.studio.as_ref().map_or(&[], |c| &c.checks),
    );
    let declared_checks = GuardSnapshot::declared_checks_from(&checks);
    let shell_permits = if role_verified {
        let key = backlot_model::permit::role_key(state, role);
        backlot_model::permit::grants_for(state, &key)
            .into_iter()
            .filter(|p| p.kind == PermitKind::Shell)
            .cloned()
            .collect()
    } else {
        vec![]
    };
    let rdir = role_dir.map_or_else(|| sdir.join("roles").join(role), Path::to_path_buf);
    AskCallerCtx {
        role: role.to_string(),
        runner: actor.map(|a| a.runner),
        role_verified,
        is_machine,
        readonly: ro,
        is_audit,
        studio_dir: Some(sdir.to_path_buf()),
        role_dir: Some(rdir),
        declared_checks,
        checks,
        shell_permits,
    }
}

pub(crate) fn machine_caller_ctx(info: &StudioGuardInfo, env: &Env) -> AskCallerCtx {
    let role = info
        .role
        .as_deref()
        .or_else(|| env.get("BACKLOT_ROLE"))
        .unwrap_or_default()
        .to_string();
    let task = actor_task(&role).or_else(|| env.get("BACKLOT_TASK").filter(|s| !s.is_empty()));
    let base_dir = info
        .work_area
        .as_deref()
        .and_then(|p| p.parent()?.parent())
        .map(Path::to_path_buf);
    let studio_dir = env
        .get("BACKLOT_MACHINE_BASE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or(base_dir);
    let declared_checks = gate(info.role_verified, &info.declared_checks);
    let checks = declared_checks
        .iter()
        .enumerate()
        .map(|(i, r)| CheckDecl::new(format!("c{i}"), r, 600))
        .collect();
    let is_audit = info.is_audit || task.is_some_and(|t| info.audit_tasks.contains(t));
    let role_dir = info
        .role_dir
        .clone()
        .or_else(|| studio_dir.as_ref().map(|b| b.join("roles").join(&role)));
    AskCallerCtx {
        role,
        runner: info.runner.clone(),
        role_verified: info.role_verified,
        is_machine: true,
        readonly: info.readonly,
        is_audit,
        studio_dir,
        role_dir,
        checks,
        declared_checks,
        shell_permits: gate(info.role_verified, &info.shell_permits),
    }
}

pub(crate) fn diagnose_allow(
    argv: &[String],
    request_cwd: &Path,
    ctx: &GitContext<'_>,
    caller: &AskCallerCtx,
) -> Fail {
    let cmd_line = join_segment_shell(argv);
    let redacted = backlot_model::redact::redact_command(&cmd_line);
    if let Some(reason) = rules::full_guard_refusal(&cmd_line, request_cwd, ctx, caller) {
        return Fail::refused(format!(
            "refused by backlot: {redacted} cannot run via a card ({reason})"
        ));
    }
    let home = rules::env_home(ctx.env);
    let roots = rules::cmd_roots(request_cwd, ctx, caller);
    let ro_cmd =
        readonly_cmd::check_command(&cmd_line, request_cwd, &roots, home.as_deref()).is_ok();
    if (caller.readonly || caller.is_audit) && !ro_cmd {
        return Fail::refused(format!(
            "refused by backlot: {redacted} is not read-only; role '{}' cannot run non-read-only commands",
            caller.role
        ));
    }
    let Some(runner) = caller.runner.as_deref() else {
        return Fail::refused(format!("'{redacted}' is already allowed without a card"));
    };
    if rules::is_pre_allowed(
        &cmd_line,
        request_cwd,
        ctx,
        caller,
        runner,
        ro_cmd,
        &roots,
        home.as_deref(),
    ) {
        return Fail::refused(format!("'{redacted}' is already allowed without a card"));
    }
    let tip = match runner {
        "cline" | "omp" => format!(
            "runner '{runner}' blocks unruled shell commands without a permission prompt \
             — run a declared check via 'backlot check-run', request permission via \
             'backlot tell director', or edit files with 'backlot ask --file'"
        ),
        _ if caps::get(runner).is_some_and(|c| !c.can_answer()) => format!(
            "runner '{runner}' cannot answer prompts via 'backlot approve' \
             — run it directly if your interactive terminal supports prompting"
        ),
        _ => format!(
            "run it directly in the shell tool so runner '{runner}' can raise a \
             permission prompt for 'backlot approve'"
        ),
    };
    let is_git_or_gh = matches!(argv.first().map(String::as_str), Some("git" | "gh"));
    let detail = if is_git_or_gh && !(caller.readonly || caller.is_audit) {
        "backlot's git/gh guard policy permits it without a card — invoke it directly \
         from an existing absolute repository path"
    } else {
        "backlot ask --run is for outward git/gh actions"
    };
    Fail::refused(format!(
        "refused by backlot: '{redacted}' does not use an outward card ({detail}); {tip}"
    ))
}

#[cfg(test)]
#[path = "hcard_outward_ask_tests.rs"]
mod tests;
