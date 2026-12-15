//! Outward-action guard (D3 & push-perms §2.1): pass-through execution of
//! the real binary past `<role>/bin`, 3-way classification (`Allow`/`Card`/`Refuse`),
//! refusal message, and ledger (`role.refused` + `outward action` attention) recording.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use backlot_model::event::{EventKind, LOOPING, OUTWARD_ACTION, PushPolicy, RefusalDisposition};
use backlot_model::{EventBy, NewEvent};

use crate::cli::{Env, check_studio_name};
use crate::guard_git::{GitContext, is_fast_path};
pub(crate) use crate::guard_prep::{
    apply_env, find_real_binary, hollywood_role_dir, prepare_role, prepare_role_bin,
    prepare_role_with, studio_role_dir,
};
use crate::guard_rules::{GuardVerdict, cap_command, classify_with_context};
use crate::store::{self, Pending, StoreError};

/// Comment placed on every generated shim so `find_real_binary` can
/// skip shims even when PATH or symlinks mask `shim_dir`.
pub(crate) const SHIM_MARKER: &str = "# backlot-guard-shim";

/// Per-role guard root (`<studio>/roles/<role>` or
/// `<state>/hollywood/roles/hollywood`) when env carries role identity
/// or `PATH` contains `<role_dir>/bin` with generated shims.
pub(crate) fn role_dir_from_env(env: &Env) -> Option<PathBuf> {
    if let (Some(base), Some(role)) = (
        env.get("BACKLOT_MACHINE_BASE")
            .filter(|s| !s.trim().is_empty()),
        env.get("BACKLOT_ROLE").filter(|s| !s.trim().is_empty()),
    ) {
        return Some(Path::new(base).join("roles").join(role));
    }
    let machine = crate::guard_machine::is_machine_role(env);
    if machine && let Some(rd) = crate::guard_machine::role_dir_from_path(env) {
        return Some(rd);
    }
    if let (Some(state_dir), Some(role)) = (env.get("BACKLOT_STATE_DIR"), env.get("BACKLOT_ROLE")) {
        if role == backlot_model::hollywood::HOLLYWOOD {
            return Some(
                PathBuf::from(state_dir)
                    .join("hollywood")
                    .join("roles")
                    .join(role),
            );
        }
        if let Some(studio_raw) = env.get("BACKLOT_STUDIO")
            && let Ok(studio) = check_studio_name(studio_raw)
        {
            return Some(
                store::studio_dir(Path::new(state_dir), &studio)
                    .join("roles")
                    .join(role),
            );
        }
    }
    if !machine {
        return crate::guard_machine::role_dir_from_path(env);
    }
    None
}

/// Derive `(studio_dir, role_key)` from env or inferred `role_dir`.
pub(crate) fn studio_role_from_env(env: &Env) -> Option<(PathBuf, String)> {
    if let (Some(state_dir), Some(studio_raw), Some(role)) = (
        env.get("BACKLOT_STATE_DIR"),
        env.get("BACKLOT_STUDIO"),
        env.get("BACKLOT_ROLE"),
    ) {
        if role == backlot_model::hollywood::HOLLYWOOD || role == "actor" {
            return None;
        }
        let studio = check_studio_name(studio_raw).ok()?;
        let sdir = store::studio_dir(Path::new(state_dir), &studio);
        return Some((sdir, role.to_string()));
    }
    let rd = role_dir_from_env(env)?;
    let role = rd.file_name()?.to_str()?.to_string();
    let roles_dir = rd.parent()?;
    if roles_dir.file_name().and_then(|n| n.to_str()) != Some("roles") {
        return None;
    }
    let sdir = roles_dir.parent()?.to_path_buf();
    sdir.join("events.jsonl").is_file().then_some((sdir, role))
}

pub(crate) fn fast_work_area(sdir: &Path, role: &str) -> Option<PathBuf> {
    if role == "director" {
        return Some(sdir.join("work").join("integration"));
    }
    backlot_model::state::actor_task(role).map(|t| sdir.join("work").join(t))
}

pub(crate) struct StudioGuardInfo {
    pub policy: PushPolicy,
    pub role_dir: Option<PathBuf>,
    pub work_area: Option<PathBuf>,
    pub repo_root: Option<PathBuf>,
    pub members: Vec<String>,
    pub readonly: bool,
    pub studio: Option<String>,
    pub audit_tasks: std::collections::BTreeSet<String>,
    pub pending_supervision_tasks: std::collections::BTreeSet<String>,
    pub permit_roots: Vec<PathBuf>,
    pub readonly_roots: Vec<PathBuf>,
    pub protected_paths: Vec<String>,
    pub verify_auto_allow: bool,
    pub snapshot_error: Option<String>,
    pub remote_role_key: Option<String>,
    pub remote_hosts: std::collections::BTreeSet<String>,
    pub remote_declined: std::collections::BTreeSet<String>,
    // Populated in Wave 1 and consumed by Wave 2 hook enforcement.
    #[cfg_attr(not(test), allow(dead_code))]
    pub shell_permits: Vec<backlot_model::permit::PermitRecord>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub declared_checks: Vec<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub runner: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub role: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub is_audit: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub role_verified: bool,
}

fn empty_guard_info(
    role_dir: Option<PathBuf>,
    work_area: Option<PathBuf>,
    studio: Option<String>,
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
        snapshot_error: None,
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

/// Load studio `PushPolicy` and role work area from the ledger, or (for a
/// machine role with `BACKLOT_ROLE_TOKEN` and no local ledger) from the
/// machine's `guard.json` snapshot (fail-closed if missing or invalid).
pub(crate) fn load_studio_guard_info(env: &Env) -> StudioGuardInfo {
    let role_dir = role_dir_from_env(env);
    if crate::guard_machine::is_machine_role(env) {
        return crate::guard_machine::load_machine_guard_info(env, role_dir);
    }
    let Some((sdir, role)) = studio_role_from_env(env) else {
        return empty_guard_info(role_dir, None, None);
    };
    let studio = sdir
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string);
    let Ok(state) = store::load_state(&sdir) else {
        return empty_guard_info(role_dir, fast_work_area(&sdir, &role), studio);
    };
    let Some(cfg) = state.studio.as_ref() else {
        return empty_guard_info(role_dir, fast_work_area(&sdir, &role), studio);
    };
    let work_area = crate::workareas::role_dir(&sdir, &cfg.repo, &role, cfg.no_git);
    let raw_actor = state.role_actor(&role);
    let readonly = raw_actor
        .as_ref()
        .is_some_and(|a| a.permission_profile == "readonly");
    let actor = (role != backlot_model::hollywood::HOLLYWOOD)
        .then_some(raw_actor)
        .flatten();
    let role_verified = actor.is_some();
    let runner = actor.as_ref().map(|a| a.runner.clone());
    let audit_tasks: std::collections::BTreeSet<String> = state
        .tasks
        .values()
        .filter(|t| t.is_readonly_or_audit())
        .map(|t| t.id.clone())
        .collect();
    let is_audit = role_verified
        && backlot_model::state::actor_task(&role).is_some_and(|t| audit_tasks.contains(t));
    let pending_supervision_tasks = state
        .tasks
        .values()
        .filter(|t| t.status == backlot_model::TaskStatus::PendingSupervision)
        .map(|t| t.id.clone())
        .collect();
    let declared_checks =
        backlot_model::guard_snapshot::GuardSnapshot::declared_checks_from(&cfg.checks);
    let key = backlot_model::permit::role_key(&state, &role);
    let grants = backlot_model::permit::grants_for(&state, &key);
    let permit_roots = grants
        .iter()
        .filter(|p| p.kind == backlot_model::event::PermitKind::Path)
        .map(|p| PathBuf::from(&p.rule))
        .collect();
    let readonly_roots = sanitize_readonly_roots(&cfg.readonly_roots, Some(&sdir), env);
    let mut protected_set: std::collections::BTreeSet<String> =
        cfg.protected_paths.iter().cloned().collect();
    for t in state.tasks.values() {
        if !t.status.is_terminal() {
            protected_set.extend(t.protect_paths.iter().cloned());
        }
    }
    let protected_paths: Vec<String> = protected_set.into_iter().collect();
    let shell_permits = if role_verified {
        grants
            .into_iter()
            .filter(|p| p.kind == backlot_model::event::PermitKind::Shell)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let remote_role_key = backlot_model::permit::resolve_role_key(&state, &role);
    let remote_hosts = remote_role_key
        .as_deref()
        .filter(|k| *k != "hollywood")
        .map(|k| backlot_model::permit::remote_hosts_for(&state, k))
        .unwrap_or_default();
    let remote_declined = remote_role_key
        .as_deref()
        .filter(|k| *k != "hollywood")
        .map(|k| {
            state
                .outward_requests
                .iter()
                .flat_map(|r| r.hosts.iter())
                .filter(|h| state.remote_host_declined_before(&role, k, h, u64::MAX))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    StudioGuardInfo {
        policy: cfg.push.clone(),
        role_dir,
        work_area: Some(work_area),
        repo_root: Some(PathBuf::from(&cfg.repo)),
        members: cfg.members.clone(),
        readonly,
        studio,
        audit_tasks,
        pending_supervision_tasks,
        permit_roots,
        readonly_roots,
        protected_paths,
        verify_auto_allow: cfg.verify_auto_allow,
        snapshot_error: None,
        remote_role_key,
        remote_hosts,
        remote_declined,
        shell_permits,
        declared_checks,
        runner,
        role: role_verified.then_some(role),
        is_audit,
        role_verified,
    }
}

fn readonly_root_overlap(canon: &Path, existing: &Path) -> bool {
    canon.starts_with(existing) || existing.starts_with(canon)
}

fn backlot_state_child(resolved: &Path, state_dir: &Path) -> bool {
    ["studios", "hollywood", "remote", "archive", "server"]
        .iter()
        .any(|sub| resolved.starts_with(state_dir.join(sub)))
}

fn readonly_root_blocked(
    resolved: &Path,
    studio_or_base: Option<&Path>,
    env: &Env,
) -> Option<&'static str> {
    if resolved.parent().is_none() {
        return Some("filesystem root '/' cannot be a readonly root");
    }
    if [
        "/tmp",
        "/private/tmp",
        "/var/tmp",
        "/private/var/tmp",
        "/var",
        "/private/var",
    ]
    .iter()
    .any(|exact| resolved == Path::new(exact))
    {
        return Some("shared temp/var root cannot be a readonly root");
    }
    if crate::permit_cmd::secret_path(resolved) {
        return Some("secret path cannot be a readonly root");
    }
    if resolved.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some(".ssh" | ".gnupg" | ".aws" | ".kube")
        )
    }) {
        return Some("credential directory cannot be a readonly root");
    }
    let home = env
        .get("HOME")
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(|h| crate::permit_cmd::deepest_canonical(Path::new(h)));
    if let Some(ref home_dir) = home
        && home_dir.starts_with(resolved)
    {
        return Some("$HOME or an ancestor of $HOME cannot be a readonly root");
    }
    let default_state = crate::permit_cmd::deepest_canonical(&store::root_dir(&env.vars));
    if readonly_root_overlap(resolved, &default_state) {
        return Some("backlot state directory cannot overlap a readonly root");
    }
    if let Some(sb_raw) = env
        .get("BACKLOT_STATE_DIR")
        .filter(|s| !s.trim().is_empty())
    {
        let sb = crate::permit_cmd::deepest_canonical(Path::new(sb_raw));
        let home_inside_sb = home.as_ref().is_some_and(|h| h.starts_with(&sb));
        if resolved == sb
            || sb.starts_with(resolved)
            || (!home_inside_sb && resolved.starts_with(&sb))
            || backlot_state_child(resolved, &sb)
        {
            return Some("BACKLOT_STATE_DIR cannot overlap a readonly root");
        }
    }
    if let Some(base) = studio_or_base {
        let base = crate::permit_cmd::deepest_canonical(base);
        let is_same_as_state_env = env
            .get("BACKLOT_STATE_DIR")
            .filter(|s| !s.trim().is_empty())
            .is_some_and(|s| crate::permit_cmd::deepest_canonical(Path::new(s)) == base);
        if !is_same_as_state_env && readonly_root_overlap(resolved, &base) {
            return Some("studio state directory cannot overlap a readonly root");
        }
    }
    None
}

/// Runtime filter on configured `readonly_roots`: keeps only existing
/// canonical directories that satisfy every model and host safety boundary.
pub(crate) fn sanitize_readonly_roots(
    raw: &[String],
    studio_or_base: Option<&Path>,
    env: &Env,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in raw {
        let Ok(norm) = backlot_model::cast::validate_readonly_root(entry) else {
            continue;
        };
        let Ok(canon) = std::fs::canonicalize(Path::new(&norm)) else {
            continue;
        };
        if !canon.is_dir() {
            continue;
        }
        if backlot_model::cast::validate_readonly_root(&canon.to_string_lossy()).is_err() {
            continue;
        }
        if readonly_root_blocked(&canon, studio_or_base, env).is_some() {
            continue;
        }
        if !out.contains(&canon) {
            out.push(canon);
        }
    }
    out
}

/// Cast-time validation for `readonly_roots` (`studio new`, `studio cast`).
/// Runs on the control host where `--machine` paths may not exist yet, so it
/// does NOT require `is_dir()`, while still checking model rules and host
/// `$HOME` / state / secret boundaries via `deepest_canonical`.
pub(crate) fn validate_cast_readonly_roots(
    roots: &[String],
    studio_or_base: Option<&Path>,
    env: &Env,
) -> Result<(), String> {
    backlot_model::cast::validate_readonly_roots(roots).map_err(|e| e.to_string())?;
    for entry in roots {
        let norm = backlot_model::cast::validate_readonly_root(entry).map_err(|e| e.to_string())?;
        let resolved = crate::permit_cmd::deepest_canonical(Path::new(&norm));
        backlot_model::cast::validate_readonly_root(&resolved.to_string_lossy())
            .map_err(|e| e.to_string())?;
        if let Some(reason) = readonly_root_blocked(&resolved, studio_or_base, env) {
            return Err(format!("bad readonly_roots entry '{entry}': {reason}"));
        }
    }
    Ok(())
}

#[derive(Debug)]
enum Skip {
    Duplicate,
}

/// Append `role.refused`, enforce the 10/turn refusal flood cap, raise
/// a deduplicated `looping` attention on the N=3 matching refusal (returning
/// `Some(rule)` for the `STOP:` trailer), and record `outward action` for
/// true outward refusals.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_verdict_to_dir(
    sdir: &Path,
    role_s: String,
    task: Option<String>,
    session: Option<String>,
    via: Option<String>,
    cwd: &Path,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
    hosts: &[String],
) -> Result<(), String> {
    record_verdict_to_dir_counted(
        sdir,
        role_s,
        task,
        session,
        via,
        cwd,
        command,
        argv,
        rule,
        disposition,
        hosts,
    )
    .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_verdict_to_dir_counted(
    sdir: &Path,
    role_s: String,
    task: Option<String>,
    session: Option<String>,
    via: Option<String>,
    cwd: &Path,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
    hosts: &[String],
) -> Result<Option<String>, String> {
    if !sdir.join("events.jsonl").is_file() {
        return Ok(None);
    }
    let cmd_s = cap_command(command);
    let mut stop_rule = None;
    let mut stop_turn_seq = 0;
    let mut stop_count = 0;
    if disposition == RefusalDisposition::Refused {
        let turn_seq = crate::refusal_help::role_turn_seq(sdir, &role_s);
        let count =
            crate::guard_probes::record_turn_refusal(sdir, &role_s, turn_seq, rule, &cmd_s)?;
        if count >= crate::liveness_progress::LOOPING_THRESHOLD {
            stop_rule = rule.map(String::from);
            stop_turn_seq = turn_seq;
            stop_count = count;
        }
        if count > crate::guard_probes::REFUSAL_TURN_FLOOD_CAP {
            return Ok(stop_rule);
        }
    }

    let redacted_argv = backlot_model::redact::redact_argv(argv);
    let cwd_s = cwd.to_string_lossy().into_owned();

    let by = EventBy {
        role: role_s.clone(),
        session,
        via,
    };
    let refused_kind = EventKind::RoleRefused {
        role: role_s.clone(),
        task,
        command: cmd_s.clone(),
        cwd: cwd_s,
        argv: redacted_argv,
        rule: rule.map(String::from),
        disposition,
        hosts: hosts.to_vec(),
    };
    store::append(sdir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(by, refused_kind),
            files: Vec::new(),
        })
    })
    .map_err(|e| format!("role.refused: {e:?}"))?;

    if disposition == RefusalDisposition::Card {
        return Ok(None);
    }

    if let Some(ref loop_rule) = stop_rule {
        let loop_role = role_s.clone();
        let loop_rule_s = loop_rule.clone();
        let loop_cmd = cmd_s.clone();
        let res = store::append(sdir, move |state, _| {
            if state
                .open_attention()
                .any(|a| a.role == loop_role && a.reason == LOOPING)
                || state.attention.iter().any(|a| {
                    a.seq >= stop_turn_seq
                        && a.role == loop_role
                        && a.reason == LOOPING
                        && crate::liveness_progress::looping_detail_matches_rule(
                            &a.detail,
                            &loop_rule_s,
                        )
                })
            {
                return Err(Skip::Duplicate);
            }
            let now = store::now_ms().max(state.role_refusals.last().map_or(0, |r| r.ts_ms));
            let alert =
                crate::liveness_progress::evaluate_looping_floored(state, &loop_role, now, 0)
                    .filter(|a| a.rule.as_deref() == Some(loop_rule_s.as_str()))
                    .unwrap_or_else(|| crate::liveness_progress::LoopingAlert {
                        role: loop_role.clone(),
                        rule: Some(loop_rule_s.clone()),
                        command: loop_cmd.clone(),
                        count: stop_count,
                        reviewer: crate::liveness_progress::reviewer_for_role(state, &loop_role),
                    });
            Ok(Pending {
                event: NewEvent::new(
                    EventBy::role("stage"),
                    EventKind::AttentionRaised {
                        role: loop_role,
                        reason: LOOPING.into(),
                        detail: crate::liveness_progress::looping_detail(&alert),
                        needs_user: false,
                        account: None,
                        reset_at_ms: None,
                    },
                ),
                files: Vec::new(),
            })
        });
        match res {
            Ok(_) | Err(StoreError::Build(Skip::Duplicate)) => {}
            Err(e) => return Err(format!("attention.raised: {e:?}")),
        }
    }

    if crate::refusal_help::is_local_containment_or_readonly_rule(rule) {
        return Ok(stop_rule);
    }

    let detail = cmd_s;
    let res = store::append(sdir, move |state, _| {
        if state
            .open_attention()
            .any(|a| a.role == role_s && a.reason == OUTWARD_ACTION && a.detail == detail)
        {
            return Err(Skip::Duplicate);
        }
        Ok(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::AttentionRaised {
                    role: role_s,
                    reason: OUTWARD_ACTION.into(),
                    detail,
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
            files: Vec::new(),
        })
    });
    match res {
        Ok(_) | Err(StoreError::Build(Skip::Duplicate)) => Ok(stop_rule),
        Err(e) => Err(format!("attention.raised: {e:?}")),
    }
}

/// Append `role.refused` and (for `Refused` only, once per open episode) raise an
/// informational `outward action` attention (`needs_user: false`) in the studio
/// ledger: the role was told to `backlot ask` if it still needs the command, so
/// nothing waits on the person. Machine roles ship signed requests over `bl.r.<rid>`.
pub(crate) fn record_verdict(
    env: &Env,
    cwd: &Path,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
) -> Result<(), String> {
    record_verdict_with_hosts(env, cwd, command, argv, rule, disposition, &[])
}

pub(crate) fn record_verdict_counted(
    env: &Env,
    cwd: &Path,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
) -> Result<Option<String>, String> {
    record_verdict_with_hosts_counted(env, cwd, command, argv, rule, disposition, &[])
}

pub(crate) fn record_verdict_with_hosts(
    env: &Env,
    cwd: &Path,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
    hosts: &[String],
) -> Result<(), String> {
    record_verdict_with_hosts_counted(env, cwd, command, argv, rule, disposition, hosts).map(|_| ())
}

fn machine_turn_key(env: &Env, base: &Path, role: &str) -> u64 {
    let sig_path = crate::signals::signals_path(base, role);
    if sig_path.is_file() {
        let tail = crate::signals::tail(&sig_path);
        if let Some(ts) = tail
            .lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<crate::signals::Signal>(line).ok())
            .find(|s| s.event == "UserPromptSubmit")
            .map(|s| s.ts_ms)
            .filter(|&ts| ts > 0)
        {
            return ts;
        }
    }
    let Some(term) = env.get("HC_TERMINAL_ID").filter(|s| !s.is_empty()) else {
        return 0;
    };
    let mut hash = 0xcbf29ce484222325u64;
    for b in term.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn record_machine_turn_stop(
    env: &Env,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
) -> Option<String> {
    if disposition != RefusalDisposition::Refused
        || crate::guard_probes::is_suppressed_probe_refusal(env, argv, rule)
    {
        return None;
    }
    let role_dir = crate::guard_machine::role_dir_from_path(env);
    let (base, role) = crate::guard_machine::machine_base_and_role(env, role_dir.as_deref())?;
    if !base.is_dir() {
        return None;
    }
    let turn_key = machine_turn_key(env, &base, &role);
    let cmd_s = cap_command(command);
    let count =
        crate::guard_probes::record_turn_refusal(&base, &role, turn_key, rule, &cmd_s).ok()?;
    if count >= crate::liveness_progress::LOOPING_THRESHOLD {
        rule.map(String::from)
    } else {
        None
    }
}

pub(crate) fn record_verdict_with_hosts_counted(
    env: &Env,
    cwd: &Path,
    command: &str,
    argv: &[String],
    rule: Option<&str>,
    disposition: RefusalDisposition,
    hosts: &[String],
) -> Result<Option<String>, String> {
    if crate::guard_machine::is_machine_role(env) {
        let local_stop = record_machine_turn_stop(env, command, argv, rule, disposition);
        let post = crate::guard_machine::record_verdict_machine_with_hosts(
            env,
            cwd,
            command,
            argv,
            rule,
            disposition,
            hosts,
        );
        return match (post, local_stop) {
            (Ok(()), stop) => Ok(stop),
            (Err(_), Some(stop)) => Ok(Some(stop)),
            (Err(e), None) => Err(e),
        };
    }
    let Some((sdir, role_s)) = studio_role_from_env(env) else {
        return Ok(None);
    };
    if !sdir.join("events.jsonl").is_file() {
        return Ok(None);
    }
    if disposition == RefusalDisposition::Refused
        && crate::guard_probes::is_suppressed_probe_refusal(env, argv, rule)
    {
        return crate::guard_probes::record_suppressed_probe(&sdir).map(|_| None);
    }

    let task = env.get("BACKLOT_TASK").map(String::from);
    let session = env.get("HC_TERMINAL_ID").map(String::from);
    record_verdict_to_dir_counted(
        &sdir,
        role_s,
        task,
        session,
        None,
        cwd,
        command,
        argv,
        rule,
        disposition,
        hosts,
    )
}

#[cfg(test)]
pub(crate) fn run_in(
    args: &[String],
    env: &Env,
    cwd: &Path,
    exec_process: bool,
) -> (ExitCode, Option<String>) {
    run_in_with_stdin(args, env, cwd, exec_process, "")
}

pub(crate) fn run_in_with_stdin(
    args: &[String],
    env: &Env,
    cwd: &Path,
    exec_process: bool,
    stdin_data: &str,
) -> (ExitCode, Option<String>) {
    let Some(name) = args.first().map(String::as_str) else {
        return (
            ExitCode::from(2),
            Some("usage: backlot guard <command> -- [<args>...]".into()),
        );
    };
    let rest = if args.get(1).map(String::as_str) == Some("--") {
        &args[2..]
    } else {
        &args[1..]
    };

    let role_dir = role_dir_from_env(env);
    let mut fast_ok = false;
    if name == "git" {
        let default_policy = PushPolicy::default();
        let fast_work = if crate::guard_machine::is_machine_role(env) {
            crate::guard_machine::machine_fast_work_area(env, role_dir.as_deref())
        } else {
            studio_role_from_env(env).and_then(|(s, r)| fast_work_area(&s, &r))
        };
        let fast_ctx = GitContext {
            role_dir: role_dir.as_deref(),
            work_area: fast_work.as_deref(),
            ..GitContext::bare(&default_policy, cwd, env)
        };
        if is_fast_path(rest, &fast_ctx) {
            fast_ok = true;
        }
    }

    if !fast_ok {
        let info = load_studio_guard_info(env);
        let ctx = GitContext::from_info(&info, &info.policy, cwd, env);
        let m = classify_with_context(name, rest, stdin_data, &ctx);
        match m.verdict {
            GuardVerdict::Allow => {
                if name == "git-push" {
                    return (ExitCode::SUCCESS, None);
                }
            }
            GuardVerdict::Card { command, rule } => {
                let _ = record_verdict(
                    env,
                    &m.spawn_cwd,
                    &command,
                    &m.argv,
                    Some(&rule),
                    RefusalDisposition::Card,
                );
                let msg = format!(
                    "refused by backlot ({rule}): sent to the person as a card; wait for the result"
                );
                return (ExitCode::from(126), Some(msg));
            }
            GuardVerdict::RemoteCard { hosts, command } => {
                let _ = record_verdict_with_hosts(
                    env,
                    &m.spawn_cwd,
                    &command,
                    &m.argv,
                    Some("remote connection"),
                    RefusalDisposition::Card,
                    &hosts,
                );
                let msg = crate::guard_remote::remote_refusal_message(
                    info.remote_role_key.as_deref(),
                    &hosts,
                    &info.remote_declined,
                );
                return (ExitCode::from(126), Some(msg));
            }
            GuardVerdict::Refuse { command, rule } => {
                let stop_rule = record_verdict_counted(
                    env,
                    &m.spawn_cwd,
                    &command,
                    &m.argv,
                    Some(&rule),
                    RefusalDisposition::Refused,
                )
                .ok()
                .flatten();
                let studio_dir = studio_role_from_env(env).map(|(s, _)| s);
                let base = crate::refusal_help::format_guard_refusal(
                    &command,
                    &rule,
                    info.snapshot_error.as_deref(),
                    role_dir.as_deref(),
                    studio_dir.as_deref(),
                );
                let msg = crate::refusal_help::append_loop_stop(base, stop_rule.as_deref());
                return (ExitCode::from(126), Some(msg));
            }
        }
    }

    let no_opt_locks = crate::guard_probes::should_disable_optional_locks(name, rest, cwd, env);
    let shim_dir = role_dir.map(|r| r.join("bin"));
    let Some(real) = find_real_binary(name, env.get("PATH"), shim_dir.as_deref()) else {
        return (
            ExitCode::from(127),
            Some(format!("{name}: command not found")),
        );
    };

    if exec_process {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            for attempt in 0..5 {
                let mut cmd = Command::new(&real);
                cmd.args(rest);
                if no_opt_locks {
                    cmd.env("GIT_OPTIONAL_LOCKS", "0");
                }
                let err = cmd.exec();
                if err.raw_os_error() == Some(libc::ETXTBSY) && attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                return (ExitCode::from(126), Some(format!("{name}: {err}")));
            }
        }
    }

    for attempt in 0..5 {
        let mut cmd = Command::new(&real);
        cmd.args(rest).current_dir(cwd);
        if !env.vars.is_empty() {
            cmd.env_clear().envs(&env.vars);
        }
        if no_opt_locks {
            cmd.env("GIT_OPTIONAL_LOCKS", "0");
        }
        match cmd.status() {
            Ok(st) => {
                let code = st.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1);
                return (ExitCode::from(code), None);
            }
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempt < 4 => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => return (ExitCode::from(126), Some(format!("{name}: {e}"))),
        }
    }
    unreachable!()
}

/// Entry point for `backlot guard <name> -- <args...>`.
pub fn run(args: &[String]) -> ExitCode {
    let env = Env::process();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut stdin_data = String::new();
    if args.first().map(String::as_str) == Some("git-push") {
        let _ = std::io::stdin()
            .take(1 << 20)
            .read_to_string(&mut stdin_data);
    }
    let (code, msg) = run_in_with_stdin(args, &env, &cwd, true, &stdin_data);
    if let Some(line) = msg {
        eprintln!("{line}");
    }
    code
}
