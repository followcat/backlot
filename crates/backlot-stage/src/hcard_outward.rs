//! Stage-side proposal, `gh pr create` precondition, staleness checking,
//! and preview formatting for `CardAction::Outward` (push-perms spec §2.2).

use std::path::{Path, PathBuf};

use backlot_model::EventBy;
use backlot_model::event::OutwardOutcome;
use backlot_model::hollywood::{CardAction, CardBase, HollywoodKind, NewHollywoodEvent};
use backlot_model::state::{OutwardRequestRecord, StudioState};

use crate::cli::{Caller, Env, Fail};
use crate::daemon::Stage;
use crate::guard::StudioGuardInfo;
use crate::guard_git::GitContext;
use crate::guard_git_env::{
    has_git_override, machine_git_override, normalize_resolve, path_inside, run_real_git,
    with_git_override,
};
use crate::guard_git_parse::parse_git_invocation;
use crate::guard_git_probe::resolve_default_remote;
use crate::guard_rules::{GuardMatch, GuardVerdict, classify_with_context};
use crate::hcard_outward_cwd::{
    effective_from_argv, ensure_outward_repo, normalize_lexical, reject_git_repo_overrides,
    repo_label, resolve_effective_cwd, resolve_request_cwd, role_cwd,
    verify_remote_outward_containment,
};
use crate::hcard_outward_env::{record_outward_completed, stage_probe_env};
use crate::hcard_outward_gh::{gh_base_flag, gh_head_flag, gh_repo_flag, parse_gh_head};
use crate::hcard_outward_git::{
    compute_git_push_binding, inspect_gh_pr, inspect_git_push, is_gh_pr_create, is_gh_pr_merge,
    resolve_gh_default_remote, verify_branch_on_remote, verify_local_git_clean,
};
use crate::hcard_outward_merge::{merge_args, recorded_merge_remote};
use crate::store::{self, HPending};

pub(crate) use crate::hcard_outward_exec::OutwardRunning;

pub(crate) type OutwardSpawn = dyn Fn(
        &Path,
        &[String],
        &Path,
        &[(String, String)],
    ) -> Result<Box<dyn crate::checkrun::CheckChild>, String>
    + Send
    + Sync;

/// Resolve `(work_area, repo_root)` for a hub or machine studio role.
pub(crate) fn outward_work_roots(
    sdir: &Path,
    cfg: &backlot_model::state::StudioConfig,
    role: &str,
) -> Result<(PathBuf, PathBuf), String> {
    if cfg.machine.is_some() {
        if cfg.no_git {
            let repo = PathBuf::from(&cfg.repo);
            return Ok((repo.clone(), repo));
        }
        let base = cfg
            .worker_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "machine base worker_dir is not recorded yet".to_string())?;
        let repo = Path::new(base.trim_end_matches('/')).join("repo");
        let work =
            crate::workareas::role_dir(Path::new(base), &repo.to_string_lossy(), role, false);
        Ok((work, repo))
    } else {
        Ok((
            crate::workareas::role_dir(sdir, &cfg.repo, role, cfg.no_git),
            PathBuf::from(&cfg.repo),
        ))
    }
}

#[path = "hcard_outward_ask.rs"]
mod ask;

fn validate_ask_run_with_ctx(
    argv: &[String],
    request_cwd: PathBuf,
    ctx: &GitContext<'_>,
    caller: &ask::AskCallerCtx,
) -> Result<(String, PathBuf), Fail> {
    if argv.is_empty() {
        return Err(Fail::usage("missing command after --run"));
    }
    if let Some(err) = ctx.snapshot_error {
        return Err(Fail::refused(format!(
            "refused by backlot ({err}): ask --run blocked until guard snapshot is valid"
        )));
    }
    let GuardMatch {
        verdict,
        effective_cwd: matched_cwd,
        ..
    } = classify_with_context(&argv[0], &argv[1..], "", ctx);
    match verdict {
        GuardVerdict::Card { command, .. } => {
            reject_git_repo_overrides(argv).map_err(Fail::refused)?;
            if let Some(work_area) = ctx.work_area {
                let effective = resolve_effective_cwd(&request_cwd, &matched_cwd, work_area)
                    .map_err(Fail::refused)?;
                let raw_eff = effective_from_argv(argv, &request_cwd);
                verify_remote_outward_containment(
                    &request_cwd,
                    &raw_eff,
                    work_area,
                    ctx.members,
                    ctx.env,
                    ctx.role_dir,
                )
                .map_err(Fail::refused)?;
                ensure_outward_repo(&argv[0], &effective, ctx.members, ctx.env, ctx.role_dir)
                    .map_err(Fail::refused)?;
            }
            Ok((command, request_cwd))
        }
        GuardVerdict::RemoteCard { command, .. } => Err(Fail::refused(format!(
            "refused by backlot: {command} uses a remote connection card (use backlot ask --remote instead)"
        ))),
        GuardVerdict::Allow => Err(ask::diagnose_allow(argv, &request_cwd, ctx, caller)),
        GuardVerdict::Refuse { command, rule } => Err(Fail::refused(format!(
            "refused by backlot: {command} cannot run via a card ({rule})"
        ))),
    }
}

/// Validate `backlot ask --run` at CLI time (`classify == Card`).
pub(crate) fn validate_ask_run(
    sdir: &Path,
    state: &StudioState,
    caller: &Caller,
    env: &Env,
    cwd: Option<&Path>,
    argv: &[String],
) -> Result<(String, PathBuf), Fail> {
    if argv.is_empty() {
        return Err(Fail::usage("missing command after --run"));
    }
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet; run 'backlot studio new' first"))?;
    let work_area = crate::workareas::role_dir(sdir, &cfg.repo, &caller.role, cfg.no_git);
    let cur = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let base_cwd = role_cwd(&cur, &work_area);
    let eff_cwd = resolve_request_cwd(cwd, &base_cwd, &work_area, true).map_err(Fail::refused)?;
    let role_dir = crate::guard::role_dir_from_env(env);
    let key = backlot_model::permit::role_key(state, &caller.role);
    let permit_roots: Vec<PathBuf> = backlot_model::permit::grants_for(state, &key)
        .into_iter()
        .filter(|p| p.kind == backlot_model::event::PermitKind::Path)
        .map(|p| normalize_resolve(&eff_cwd, Path::new(&p.rule)))
        .collect();
    let readonly = state
        .role_actor(&caller.role)
        .is_some_and(|a| a.permission_profile == "readonly");
    let audit_tasks: std::collections::BTreeSet<String> = state
        .tasks
        .iter()
        .filter(|(_, t)| t.is_readonly_or_audit())
        .map(|(id, _)| id.clone())
        .collect();
    let ctx = GitContext {
        role_dir: role_dir.as_deref(),
        work_area: Some(&work_area),
        repo_root: Some(Path::new(&cfg.repo)),
        members: &cfg.members,
        readonly,
        studio: Some(cfg.title.as_str()),
        audit_tasks: Some(&audit_tasks),
        permit_roots: &permit_roots,
        ..GitContext::bare(&cfg.push, &eff_cwd, env)
    };
    let ask_ctx = ask::hub_caller_ctx(
        sdir,
        state,
        &caller.role,
        caller.task.as_deref(),
        role_dir.as_deref(),
        false,
    );
    validate_ask_run_with_ctx(argv, eff_cwd.clone(), &ctx, &ask_ctx)
}

/// Validate `ask --run` on a machine role using `load_studio_guard_info(env)`
/// (fail-closed if `<machine base>/guard.json` is missing or malformed).
pub(crate) fn validate_ask_run_machine(
    env: &Env,
    cwd: Option<&Path>,
    argv: &[String],
) -> Result<(String, PathBuf), Fail> {
    if argv.is_empty() {
        return Err(Fail::usage("missing command after --run"));
    }
    let info: StudioGuardInfo = crate::guard::load_studio_guard_info(env);
    if let Some(err) = info.snapshot_error.as_deref() {
        return Err(Fail::refused(format!(
            "refused by backlot ({err}): ask --run blocked until guard snapshot is valid"
        )));
    }
    let cur = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let work_area = info
        .work_area
        .clone()
        .ok_or_else(|| Fail::refused("outward work area is not recorded yet"))?;
    let base_cwd = role_cwd(&cur, &work_area);
    let eff_cwd = resolve_request_cwd(cwd, &base_cwd, &work_area, true).map_err(Fail::refused)?;
    let ctx = GitContext::from_info(&info, &info.policy, &eff_cwd, env);
    let ask_ctx = ask::machine_caller_ctx(&info, env);
    validate_ask_run_with_ctx(argv, eff_cwd.clone(), &ctx, &ask_ctx)
}

/// Re-validate a machine role's `RoleAction::AskRun` on the hub against the
/// authoritative hub state (caller wraps git probes with `with_git_override`).
pub(crate) fn validate_ask_run_hub_machine(
    sdir: &Path,
    state: &StudioState,
    role: &str,
    env: &Env,
    cwd: Option<&str>,
    argv: &[String],
) -> Result<(String, PathBuf), Fail> {
    if argv.is_empty() {
        return Err(Fail::usage("missing command after --run"));
    }
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet; run 'backlot studio new' first"))?;
    let (work_area, repo_root) = outward_work_roots(sdir, cfg, role).map_err(Fail::refused)?;
    let eff_cwd = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => resolve_request_cwd(Some(Path::new(raw)), &work_area, &work_area, false)
            .map_err(Fail::refused)?,
        None => work_area.clone(),
    };
    let key = backlot_model::permit::role_key(state, role);
    let permit_roots: Vec<PathBuf> = backlot_model::permit::grants_for(state, &key)
        .into_iter()
        .filter(|p| p.kind == backlot_model::event::PermitKind::Path)
        .map(|p| normalize_resolve(&eff_cwd, Path::new(&p.rule)))
        .collect();
    let readonly = state
        .role_actor(role)
        .is_some_and(|a| a.permission_profile == "readonly");
    let audit_tasks: std::collections::BTreeSet<String> = state
        .tasks
        .iter()
        .filter(|(_, t)| t.is_readonly_or_audit())
        .map(|(id, _)| id.clone())
        .collect();
    let ctx = GitContext {
        work_area: Some(&work_area),
        repo_root: Some(&repo_root),
        members: &cfg.members,
        readonly,
        studio: state.studio.as_ref().map(|_| cfg.title.as_str()),
        audit_tasks: Some(&audit_tasks),
        permit_roots: &permit_roots,
        ..GitContext::bare(&cfg.push, &eff_cwd, env)
    };
    let ask_ctx = ask::hub_caller_ctx(
        sdir,
        state,
        role,
        backlot_model::state::actor_task(role),
        None,
        true,
    );
    validate_ask_run_with_ctx(argv, eff_cwd.clone(), &ctx, &ask_ctx)
}

impl Stage {
    fn collect_outward_studios(&self) -> Result<Vec<(String, StudioState)>, Fail> {
        if !self.cached.is_empty() {
            Ok(self
                .cached
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect())
        } else {
            let names = store::studios(&self.base).map_err(|e| Fail::refused(e.to_string()))?;
            let mut list = Vec::new();
            for name in names {
                let sdir = store::studio_dir(&self.base, &name);
                if let Ok(st) = store::load_state(&sdir) {
                    list.push((name, st));
                }
            }
            Ok(list)
        }
    }

    pub(crate) fn record_proposal_result(
        &self,
        hdir: &Path,
        sdir: &Path,
        req: &OutwardRequestRecord,
        result: Result<(CardAction, String, CardBase), String>,
    ) {
        match result {
            Ok((action, why, base)) => {
                let _ = std::fs::create_dir_all(hdir);
                let event = NewHollywoodEvent::new(
                    EventBy::role("stage"),
                    HollywoodKind::CardProposed { action, why, base },
                );
                let _ = store::append_hollywood(hdir, |_, _| {
                    Ok::<_, std::convert::Infallible>(HPending {
                        event,
                        files: Vec::new(),
                    })
                });
                self.hrefresh(hdir);
            }
            Err(reason) => record_outward_completed(
                sdir,
                0,
                req.seq,
                OutwardOutcome::Failed,
                None,
                reason,
                None,
            ),
        }
    }

    /// Propose `CardAction::Outward` cards for uncarded `role.refused (Card)`
    /// or `outward.requested` events across all known studios.
    #[cfg(test)]
    pub(crate) fn propose_outward(&self, hdir: &Path) -> Result<(), Fail> {
        for (studio_name, state) in self.collect_outward_studios()? {
            if !crate::cli::valid_studio_name(&studio_name)
                || state.studio.is_none()
                || state.finished.is_some()
            {
                continue;
            }
            let sdir = store::studio_dir(&self.base, &studio_name);
            let machine = state.studio.as_ref().and_then(|c| c.machine.clone());
            for req in &state.outward_requests {
                if !req.hosts.is_empty() {
                    self.propose_remote_request(hdir, &sdir, &studio_name, &state, req);
                    continue;
                }
                if self.hstate.borrow().has_outward_card(&studio_name, req.seq)
                    || state.has_outward_source_completed(req.seq)
                {
                    continue;
                }
                let result = match machine.as_ref() {
                    Some(m) => {
                        let runner = machine_git_override(self.exec_bridge.clone(), m.clone());
                        with_git_override(runner, || {
                            build_proposal(&studio_name, &sdir, &state, req)
                        })
                    }
                    None => build_proposal(&studio_name, &sdir, &state, req),
                };
                self.record_proposal_result(hdir, &sdir, req, result);
            }
        }
        Ok(())
    }

    /// Async outward proposal pass for [`Stage::hollywood`] / async tests:
    /// offloads machine-studio git inspection onto `spawn_blocking`.
    pub(crate) async fn propose_outward_async(&self, hdir: &Path) -> Result<(), Fail> {
        for (studio_name, state) in self.collect_outward_studios()? {
            if !crate::cli::valid_studio_name(&studio_name)
                || state.studio.is_none()
                || state.finished.is_some()
            {
                continue;
            }
            let sdir = store::studio_dir(&self.base, &studio_name);
            let machine = state.studio.as_ref().and_then(|c| c.machine.clone());
            for req in &state.outward_requests {
                if !req.hosts.is_empty() {
                    self.propose_remote_request(hdir, &sdir, &studio_name, &state, req);
                    continue;
                }
                if self.hstate.borrow().has_outward_card(&studio_name, req.seq)
                    || state.has_outward_source_completed(req.seq)
                {
                    continue;
                }
                let result = match machine.as_ref() {
                    Some(m) => {
                        let studio_in = studio_name.clone();
                        let sdir_in = sdir.clone();
                        let state_in = state.clone();
                        let req_in = req.clone();
                        let exec = self.exec_bridge.clone();
                        let machine_in = m.clone();
                        tokio::task::spawn_blocking(move || {
                            let runner = machine_git_override(exec, machine_in);
                            with_git_override(runner, || {
                                build_proposal(&studio_in, &sdir_in, &state_in, &req_in)
                            })
                        })
                        .await
                        .map_err(|e| Fail::refused(format!("outward proposal task: {e}")))?
                    }
                    None => build_proposal(&studio_name, &sdir, &state, req),
                };
                self.record_proposal_result(hdir, &sdir, req, result);
            }
        }
        Ok(())
    }
}

fn build_proposal(
    studio: &str,
    sdir: &Path,
    state: &StudioState,
    req: &OutwardRequestRecord,
) -> Result<(CardAction, String, CardBase), String> {
    if req.argv.is_empty() {
        return Err("outward request has empty argv".into());
    }
    reject_git_repo_overrides(&req.argv)?;
    let cfg = state.studio.as_ref().ok_or("no studio config")?;
    let (work_area, repo_root) = outward_work_roots(sdir, cfg, &req.role)?;
    let cwd = Path::new(&req.cwd);
    if cfg.machine.is_none() {
        if !cwd.is_dir() {
            return Err(format!(
                "outward request directory '{}' does not exist; re-run from an existing directory",
                cwd.display()
            ));
        }
    } else if !has_git_override() {
        return Err("machine outward check requires machine.exec git runner".into());
    }
    let (norm_cwd, norm_work) = if has_git_override() {
        (normalize_lexical(cwd, cwd), normalize_lexical(cwd, &work_area))
    } else {
        (normalize_resolve(cwd, cwd), normalize_resolve(cwd, &work_area))
    };
    if !path_inside(&norm_cwd, &[norm_work]) {
        return Err("outward cwd outside role work area".into());
    }
    let clean = stage_probe_env();
    let ctx = GitContext {
        work_area: Some(&work_area),
        repo_root: Some(&repo_root),
        members: &cfg.members,
        ..GitContext::bare(&cfg.push, cwd, &clean)
    };
    let GuardMatch {
        verdict,
        effective_cwd: matched_cwd,
        ..
    } = classify_with_context(&req.argv[0], &req.argv[1..], "", &ctx);
    let rule = match verdict {
        GuardVerdict::Card { rule, .. } => rule,
        GuardVerdict::RemoteCard { .. } => {
            return Err("remote connection uses a remote access card".into());
        }
        GuardVerdict::Allow => return Err("outward command no longer needs a card".into()),
        GuardVerdict::Refuse { rule, .. } => {
            return Err(format!("outward command cannot run via a card ({rule})"));
        }
    };
    let eff_cwd = resolve_effective_cwd(cwd, &matched_cwd, &work_area)?;
    let raw_eff = effective_from_argv(&req.argv, cwd);
    verify_remote_outward_containment(cwd, &raw_eff, &work_area, &cfg.members, &clean, None)?;
    ensure_outward_repo(&req.argv[0], &eff_cwd, &cfg.members, &clean, None)?;
    if !is_gh_pr_merge(&req.argv) {
        verify_local_git_clean(&eff_cwd, &clean)?;
    }

    let Some((0, top_out, _)) =
        run_real_git(&["rev-parse", "--show-toplevel"], &eff_cwd, &clean, None)
    else {
        return Err(format!(
            "cannot resolve the repository for outward target '{}'",
            eff_cwd.display()
        ));
    };
    let repo_top = top_out.trim().to_string();
    let Some((0, head_out, _)) = run_real_git(&["rev-parse", "HEAD"], &eff_cwd, &clean, None)
    else {
        return Err(format!("cannot resolve HEAD in '{}'", eff_cwd.display()));
    };
    let mut head_oid = head_out.trim().to_string();

    let (remote_url, remote_ref, remote_oid, commits, commits_total) = if is_gh_pr_create(&req.argv)
    {
        inspect_gh_pr(&req.argv, &eff_cwd, &ctx, cfg, &head_oid)?
    } else if is_gh_pr_merge(&req.argv) {
        // The card names the recorded repository and the pinned head, and
        // `--match-head-commit` makes `gh` refuse a head that moved since.
        let m = merge_args(&req.argv[1..])?;
        let url = recorded_merge_remote(&m.repo, &eff_cwd, &ctx)?;
        (
            url,
            format!("refs/pull/{}/head", m.number),
            m.head,
            Vec::new(),
            0,
        )
    } else if req.argv[0].rsplit('/').next() == Some("git") {
        let inspected = inspect_git_push(&req.argv[1..], &eff_cwd, &ctx, &head_oid)?;
        head_oid = inspected.bound_oid;
        (
            inspected.remote_url,
            inspected.remote_ref,
            inspected.remote_oid,
            inspected.commits,
            inspected.commits_total,
        )
    } else {
        return Err(format!("unsupported outward command '{}'", req.argv[0]));
    };

    let why = req
        .why
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| req.rule.clone())
        .unwrap_or_else(|| rule.clone());
    let repo_display = repo_label(&repo_top, &cfg.members);
    let action = CardAction::Outward {
        studio: studio.into(),
        role: req.role.clone(),
        source_seq: req.seq,
        argv: req.argv.clone(),
        cwd: req.cwd.clone(),
        repo: repo_top.clone(),
        repo_label: Some(repo_display),
        remote_url,
        rule,
        commits,
        commits_total,
    };
    let base = CardBase::GitHead {
        repo: repo_top,
        head_oid,
        remote_ref,
        remote_oid,
    };
    Ok((action, why, base))
}

/// Check git push refspecs / `HEAD` and `gh pr create` remote branch staleness
/// at apply/execution time.
pub(crate) fn outward_stale(
    action: &CardAction,
    base: &CardBase,
    studio: Option<&StudioState>,
) -> Option<String> {
    if studio
        .and_then(|s| s.studio.as_ref())
        .is_some_and(|c| c.machine.is_some())
        && !has_git_override()
    {
        return None;
    }
    let (
        CardAction::Outward {
            role,
            argv,
            cwd,
            remote_url,
            ..
        },
        CardBase::GitHead {
            head_oid,
            remote_ref,
            remote_oid,
            ..
        },
    ) = (action, base)
    else {
        return None;
    };
    if is_gh_pr_merge(argv) {
        return None;
    }
    if let Err(e) = reject_git_repo_overrides(argv) {
        return Some(e);
    }
    let cwd_p = Path::new(cwd);
    let eff_cwd = effective_from_argv(argv, cwd_p);
    let clean = stage_probe_env();

    let parsed_git = argv
        .first()
        .and_then(|a| Path::new(a).file_name())
        .is_some_and(|n| n == "git")
        .then(|| parse_git_invocation(&argv[1..]));
    if let Some(parsed) = parsed_git
        && parsed.subcmd.as_deref() == Some("push")
    {
        // An argv the push parser refuses (force/delete/unknown options)
        // defers to classification, which fails the card as `Failed`, not stale.
        let Ok(pushed) = crate::guard_git_push_opts::parse_push_args(&parsed.sub_args) else {
            return None;
        };
        if pushed
            .positional
            .iter()
            .skip(1)
            .any(|s| s.starts_with('+') || s.starts_with(':'))
        {
            return None;
        }
        let default_policy = backlot_model::event::PushPolicy::default();
        let policy = studio
            .and_then(|s| s.studio.as_ref())
            .map_or(&default_policy, |c| &c.push);
        let ctx = GitContext::bare(policy, &eff_cwd, &clean);
        let (cur_bound, label) = match compute_git_push_binding(&argv[1..], &eff_cwd, &ctx) {
            Ok(b) => b,
            Err(e) => return Some(format!("cannot verify push refs ({e})")),
        };
        if cur_bound != *head_oid {
            if head_oid.starts_with("specs:")
                || head_oid.starts_with("refs:")
                || cur_bound.starts_with("specs:")
                || cur_bound.starts_with("refs:")
            {
                return Some(format!("{label} moved since proposal"));
            }
            let was: String = head_oid.chars().take(7).collect();
            let now: String = cur_bound.chars().take(7).collect();
            if label == "HEAD" {
                return Some(format!("HEAD moved (was {was}, now {now})"));
            }
            return Some(format!("ref '{label}' moved (was {was}, now {now})"));
        }
        return None;
    }

    // A PR with an explicit `-H`/`--head` names its head branch directly: the
    // card holds while that branch still stands where it was proposed
    // (`remote_oid`), wherever the proposing checkout's `HEAD` moves since.
    let pr_names_head = if is_gh_pr_create(argv) {
        let raw_head = match gh_head_flag(argv) {
            Ok(h) => h,
            Err(e) => return Some(e),
        };
        if let Err(e) = gh_base_flag(argv) {
            return Some(e);
        }
        if let Some(ref raw) = raw_head
            && let Err(e) = parse_gh_head(raw, remote_url)
        {
            return Some(e);
        }
        raw_head.is_some()
    } else {
        false
    };
    let cur_head = run_real_git(&["rev-parse", "HEAD"], &eff_cwd, &clean, None)
        .and_then(|(c, out, _)| (c == 0).then(|| out.trim().to_string()))
        .unwrap_or_default();
    if cur_head != *head_oid && !pr_names_head {
        let was: String = head_oid.chars().take(7).collect();
        let now: String = cur_head.chars().take(7).collect();
        return Some(format!("HEAD moved (was {was}, now {now})"));
    }
    if is_gh_pr_create(argv)
        && let Some(st) = studio
        && let Some(cfg) = &st.studio
    {
        let repo_root = cfg
            .machine
            .as_ref()
            .and(cfg.worker_dir.as_deref())
            .filter(|_| !cfg.no_git)
            .map(|w| Path::new(w.trim_end_matches('/')).join("repo"))
            .unwrap_or_else(|| PathBuf::from(&cfg.repo));
        let work_area = cfg
            .machine
            .as_ref()
            .and(cfg.worker_dir.as_deref())
            .filter(|_| !cfg.no_git)
            .map(|w| {
                crate::workareas::role_dir(Path::new(w), &repo_root.to_string_lossy(), role, false)
            });
        let branch = remote_ref.strip_prefix("refs/heads/").unwrap_or(remote_ref);
        let ctx = GitContext {
            work_area: work_area.as_deref(),
            repo_root: Some(&repo_root),
            members: &cfg.members,
            ..GitContext::bare(&cfg.push, &eff_cwd, &clean)
        };
        let repo_flag = match gh_repo_flag(argv) {
            Ok(f) => f,
            Err(e) => return Some(e),
        };
        let remote_name = if repo_flag.is_some() {
            resolve_default_remote(&eff_cwd, Some(branch), &ctx)
        } else {
            match resolve_gh_default_remote(&eff_cwd, &ctx) {
                Ok(r) => r,
                Err(e) => return Some(e),
            }
        };
        if let Err(e) =
            crate::hcard_outward_bind::execution_drift(argv, remote_url, &eff_cwd, &ctx)
        {
            return Some(e);
        }
        let pinned = if pr_names_head { remote_oid } else { &cur_head };
        if let Err(e) = verify_branch_on_remote(
            &cfg.push,
            &eff_cwd,
            &clean,
            &remote_name,
            remote_url,
            branch,
            pinned,
        ) {
            return Some(e);
        }
    }
    None
}

/// Append detailed preview lines for an `Outward` card action in `backlot card show`.
pub(crate) fn append_outward_preview(out: &mut String, action: &CardAction, base: &CardBase) {
    let CardAction::Outward {
        studio,
        role,
        argv,
        cwd,
        repo,
        repo_label,
        remote_url,
        rule,
        commits,
        commits_total,
        ..
    } = action
    else {
        return;
    };
    let repo_display = repo_label.as_deref().unwrap_or(repo);
    let remote_ref = match base {
        CardBase::GitHead { remote_ref, .. } => remote_ref.as_str(),
        _ => "",
    };
    let spawn = Path::new(cwd);
    let (_, target) = crate::hcard_outward_cwd::spawn_and_target(spawn, argv);
    out.push_str(&format!(
        "\nstudio: {studio}\nrole: {role}\ncommand: {}\ndirectory: {}\ntarget: {}\nrepo: {repo_display}\nremote: {}\nref: {remote_ref}\nrule: {rule}",
        backlot_model::redact::redact_command(&argv.join(" ")),
        spawn.display(),
        target.display(),
        backlot_model::redact::redact_command(remote_url),
    ));
    if commits.is_empty() && *commits_total == 0 {
        out.push_str("\ncommits: (none)");
    } else {
        out.push_str(&format!("\ncommits ({commits_total}):"));
        for line in commits.iter().take(20) {
            out.push_str(&format!("\n  {line}"));
        }
        if (*commits_total as usize) > commits.len() {
            out.push_str(&format!(
                "\n  … (+{} more)",
                (*commits_total as usize) - commits.len()
            ));
        }
    }
}

#[cfg(test)]
#[path = "hcard_outward_tests.rs"]
mod tests;
