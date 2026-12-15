//! Machine-role guard support (B4 slice 7): detect machine callers
//! (`BACKLOT_ROLE_TOKEN` set with no local ledger), load `StudioGuardInfo` from
//! `<machine base>/guard.json` fail-closed, and ship guard refusals to the hub
//! via signed `bl.r.<rid>` role requests without waiting on the hub.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use backlot_model::event::{PushPolicy, RefusalDisposition};
use backlot_model::guard_snapshot::GuardSnapshot;
use backlot_model::role_wire::RoleAction;

use crate::cli::{Env, check_studio_name};
use crate::guard::{StudioGuardInfo, fast_work_area};
use crate::guard_prep::is_guard_shim_file;
use crate::guard_rules::cap_command;
use crate::guard_snapshot_sync::SNAPSHOT_FILE;
use crate::store;

const REFUSAL_POST_TIMEOUT: Duration = Duration::from_millis(400);

/// Scan `PATH` entries for a `<role_dir>/bin` containing our guard shim.
pub(crate) fn role_dir_from_path(env: &Env) -> Option<PathBuf> {
    let path_env = env.get("PATH")?;
    for entry in path_env.split(':').filter(|s| !s.is_empty()) {
        let dir = Path::new(entry);
        if dir.file_name().and_then(|n| n.to_str()) == Some("bin")
            && is_guard_shim_file(&dir.join("git"))
            && let Some(role_dir) = dir.parent()
            && role_dir.join("git-hooks/pre-push").is_file()
        {
            return Some(role_dir.to_path_buf());
        }
    }
    None
}

fn has_local_ledger(env: &Env) -> bool {
    if let (Some(state_dir), Some(studio_raw)) =
        (env.get("BACKLOT_STATE_DIR"), env.get("BACKLOT_STUDIO"))
        && let Ok(studio) = check_studio_name(studio_raw)
        && store::studio_dir(Path::new(state_dir), &studio)
            .join("events.jsonl")
            .is_file()
    {
        return true;
    }
    if let Some(rd) = role_dir_from_path(env)
        && let Some(roles_dir) = rd.parent()
        && roles_dir.file_name().and_then(|n| n.to_str()) == Some("roles")
        && let Some(sdir) = roles_dir.parent()
        && sdir.join("events.jsonl").is_file()
    {
        return true;
    }
    false
}

/// True when the caller is a machine role: the stage launched it with
/// `BACKLOT_MACHINE_BASE`, or it holds a `BACKLOT_ROLE_TOKEN` and no studio
/// ledger exists locally. The launch marker wins, so an `events.jsonl`
/// planted in the role's base never turns a machine role back into a hub
/// role that reads its policy from that file.
pub(crate) fn is_machine_role(env: &Env) -> bool {
    let launched_on_machine = env
        .get("BACKLOT_MACHINE_BASE")
        .is_some_and(|b| !b.trim().is_empty());
    let token = env
        .get("BACKLOT_ROLE_TOKEN")
        .is_some_and(|t| !t.trim().is_empty());
    launched_on_machine || (token && !has_local_ledger(env))
}

/// Resolve `<machine base>` from `BACKLOT_MACHINE_BASE` or `<role_dir>/../..`.
pub(crate) fn machine_base_from_env(env: &Env, role_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(base) = env
        .get("BACKLOT_MACHINE_BASE")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(PathBuf::from(base));
    }
    let rd = role_dir?;
    let roles_dir = rd.parent()?;
    if roles_dir.file_name().and_then(|n| n.to_str()) != Some("roles") {
        return None;
    }
    roles_dir.parent().map(Path::to_path_buf)
}

/// Resolve `(machine_base, role)` for fast-path work area and suppressed-probe
/// checks when running as a machine role.
pub(crate) fn machine_base_and_role(
    env: &Env,
    role_dir: Option<&Path>,
) -> Option<(PathBuf, String)> {
    let base = machine_base_from_env(env, role_dir)?;
    let role = env
        .get("BACKLOT_ROLE")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            role_dir
                .and_then(|rd| rd.file_name())
                .and_then(|n| n.to_str())
                .map(str::to_string)
        })?;
    Some((base, role))
}

/// Derive fast-path work area (`<machine base>/work/<t>` or `integration`)
/// without reading `guard.json`.
pub(crate) fn machine_fast_work_area(env: &Env, role_dir: Option<&Path>) -> Option<PathBuf> {
    let (base, role) = machine_base_and_role(env, role_dir)?;
    fast_work_area(&base, &role)
}

fn snapshot_path_candidates(env: &Env, role_dir: Option<&Path>) -> Vec<PathBuf> {
    if let Some(base) = machine_base_from_env(env, role_dir) {
        return vec![base.join(SNAPSHOT_FILE)];
    }
    let Some(sd) = env
        .get("BACKLOT_STATE_DIR")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };
    let sd_p = Path::new(sd);
    if let Some(studio) = env
        .get("BACKLOT_STUDIO")
        .and_then(|s| check_studio_name(s).ok())
    {
        return vec![
            sd_p.join("studios").join(&studio).join(SNAPSHOT_FILE),
            sd_p.join("remote").join(&studio).join(SNAPSHOT_FILE),
            sd_p.join(SNAPSHOT_FILE),
        ];
    }
    vec![sd_p.join(SNAPSHOT_FILE)]
}

fn select_snapshot_path(env: &Env, role_dir: Option<&Path>) -> Option<PathBuf> {
    let candidates = snapshot_path_candidates(env, role_dir);
    candidates
        .iter()
        .find(|p| std::fs::symlink_metadata(p).is_ok())
        .cloned()
        .or_else(|| candidates.into_iter().next())
}

fn fail_closed(
    role_dir: Option<PathBuf>,
    work_area: Option<PathBuf>,
    studio: Option<String>,
    err: String,
) -> StudioGuardInfo {
    StudioGuardInfo {
        policy: PushPolicy::default(),
        role_dir,
        work_area,
        repo_root: None,
        members: Vec::new(),
        readonly: false,
        studio,
        audit_tasks: std::collections::BTreeSet::new(),
        pending_supervision_tasks: std::collections::BTreeSet::new(),
        permit_roots: Vec::new(),
        readonly_roots: Vec::new(),
        protected_paths: Vec::new(),
        verify_auto_allow: false,
        snapshot_error: Some(err),
        remote_role_key: None,
        remote_hosts: std::collections::BTreeSet::new(),
        remote_declined: std::collections::BTreeSet::new(),
        shell_permits: Vec::new(),
        declared_checks: Vec::new(),
        runner: None,
        role: None,
        is_audit: false,
        role_verified: false,
    }
}

/// Build [`StudioGuardInfo`] from `<machine base>/guard.json`, failing closed
/// with `snapshot_error: Some(...)` if missing, unreadable or malformed.
pub(crate) fn load_machine_guard_info(env: &Env, role_dir: Option<PathBuf>) -> StudioGuardInfo {
    let role_name = env
        .get("BACKLOT_ROLE")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            role_dir
                .as_ref()
                .and_then(|rd| rd.file_name())
                .and_then(|n| n.to_str())
                .map(str::to_string)
        });
    let expected_studio = env
        .get("BACKLOT_STUDIO")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let fast_work = machine_fast_work_area(env, role_dir.as_deref());

    let Some(snap_path) = select_snapshot_path(env, role_dir.as_deref()) else {
        return fail_closed(
            role_dir,
            fast_work,
            expected_studio.map(str::to_string),
            "missing machine guard policy snapshot path".into(),
        );
    };

    let raw = match std::fs::read_to_string(&snap_path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return fail_closed(
                role_dir,
                fast_work,
                expected_studio.map(str::to_string),
                format!("missing guard policy snapshot {}", snap_path.display()),
            );
        }
        Err(e) => {
            return fail_closed(
                role_dir,
                fast_work,
                expected_studio.map(str::to_string),
                format!(
                    "unreadable guard policy snapshot {}: {e}",
                    snap_path.display()
                ),
            );
        }
    };

    let snap: GuardSnapshot = match serde_json::from_str(&raw) {
        Ok(s) => s,
        Err(e) => {
            return fail_closed(
                role_dir,
                fast_work,
                expected_studio.map(str::to_string),
                format!(
                    "malformed guard policy snapshot {}: {e}",
                    snap_path.display()
                ),
            );
        }
    };
    if let Err(e) = snap.validate(expected_studio) {
        return fail_closed(
            role_dir,
            fast_work,
            expected_studio.map(str::to_string),
            format!(
                "malformed guard policy snapshot {}: {e}",
                snap_path.display()
            ),
        );
    }

    let role = role_name.as_deref().unwrap_or("");
    let work_area = (!role.is_empty())
        .then(|| snap.work_area_for(role))
        .flatten()
        .map(PathBuf::from);
    let role_verified = work_area.is_some()
        && role_dir.is_some()
        && !role.is_empty()
        && role != backlot_model::hollywood::HOLLYWOOD
        && snap.role_runners.contains_key(role);
    let runner = role_verified
        .then(|| snap.role_runners.get(role).cloned())
        .flatten();
    let readonly = !role.is_empty() && snap.is_readonly(role);
    let is_audit = role_verified
        && backlot_model::state::actor_task(role).is_some_and(|t| snap.audit_tasks.contains(t));
    let permit_roots = if role.is_empty() {
        Vec::new()
    } else {
        snap.permit_roots_for(role)
            .into_iter()
            .map(PathBuf::from)
            .collect()
    };
    let snap_base = machine_base_from_env(env, role_dir.as_deref());
    let readonly_roots =
        crate::guard::sanitize_readonly_roots(&snap.readonly_roots, snap_base.as_deref(), env);
    let shell_permits = if role_verified {
        snap.shell_permits_for(role)
    } else {
        Vec::new()
    };
    let remote_role_key = role_name.as_deref().and_then(|r| snap.remote_role_key(r));
    let remote_hosts = remote_role_key
        .as_deref()
        .filter(|k| *k != "hollywood")
        .map(|k| snap.remote_hosts_for(k))
        .unwrap_or_default();

    StudioGuardInfo {
        policy: snap.push,
        role_dir,
        work_area,
        repo_root: snap.repo_root.map(PathBuf::from),
        members: snap.members,
        readonly,
        studio: Some(snap.studio),
        audit_tasks: snap.audit_tasks,
        pending_supervision_tasks: snap.pending_supervision_tasks,
        permit_roots,
        readonly_roots,
        protected_paths: snap.protected_paths,
        verify_auto_allow: snap.verify_auto_allow,
        snapshot_error: None,
        remote_role_key,
        remote_hosts,
        remote_declined: std::collections::BTreeSet::new(),
        shell_permits,
        declared_checks: snap.declared_checks,
        runner,
        role: role_verified.then(|| role.to_string()),
        is_audit,
        role_verified,
    }
}

/// Best-effort post of a machine guard refusal onto `bl.r.<rid>` with a short
/// bound. Never blocks the local refusal on the hub.
pub(crate) fn record_verdict_machine_with_hosts(
    env: &Env,
    cwd: &Path,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
    hosts: &[String],
) -> Result<(), String> {
    if disposition == RefusalDisposition::Refused
        && crate::guard_probes::is_suppressed_probe_refusal(env, argv, rule)
    {
        return Ok(());
    }
    let task = env
        .get("BACKLOT_TASK")
        .filter(|s| !s.is_empty())
        .map(String::from);
    let session = env
        .get("HC_TERMINAL_ID")
        .filter(|s| !s.is_empty())
        .map(String::from);
    let action = RoleAction::GuardRefused {
        task,
        command: cap_command(command),
        cwd: cwd.to_string_lossy().into_owned(),
        argv: backlot_model::redact::redact_argv(argv),
        rule: rule.map(String::from),
        disposition,
        session,
        hosts: hosts.to_vec(),
    };
    crate::role_map::post_fire_and_forget(env, action, REFUSAL_POST_TIMEOUT)
}
