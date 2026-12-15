//! `HEAD`-pinned offline preflight gate & requirement-level evidence budget
//! (`backlot evidence check|record|status`).
//!
//! Before any live evidence run (via `backlot ask --run --evidence` or
//! `backlot evidence record`), the stage verifies four mechanical invariants:
//! 1. The requirement version's `evidence_budget_per_req` (if configured) has
//!    remaining capacity (otherwise raises `evidence budget exhausted` and
//!    refuses until `req.version` is bumped or the task closes out without a
//!    live run).
//! 2. Every `required_artifacts` declared on the task exists in the ledger and
//!    passes SHA-256 + byte-size verification under `<studio>/artifacts/`.
//! 3. The task's git worktree is clean (`git status --porcelain` is empty) and
//!    has a resolvable `HEAD` commit SHA.
//! 4. If the task declares a `preflight_check`, `evidence.preflight_passed`
//!    exists for `(task, preflight_check, current_HEAD)` — any new commit or
//!    dirty edit invalidates older preflight passes.

use std::path::{Path, PathBuf};

use backlot_model::event::{ArtifactKind, EVIDENCE_BUDGET_EXHAUSTED, EventKind, EvidenceOutcome};
use backlot_model::state::StudioState;
use backlot_model::{EventBy, NewEvent};

use crate::args::{Cmd, Common, EvidenceCmd, It, common_flag, eq, usage};
use crate::args_usage::U_EVIDENCE;
use crate::cli::{Caller, Env, Fail};
use crate::store::{self, Pending};

/// Resolved clean-worktree `HEAD` commit and readiness summary for one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EvidenceReadiness {
    pub(crate) task: String,
    pub(crate) requirement_version: u32,
    pub(crate) head_commit: String,
    pub(crate) preflight_check: Option<String>,
    pub(crate) required_artifacts: Vec<String>,
    pub(crate) runs_used: u32,
    pub(crate) budget: Option<u32>,
}

/// Probe `(is_clean, head_sha)` for a git worktree using bounded `real_git`.
pub(crate) fn worktree_clean_head(work_area: &Path) -> Result<(bool, String), Fail> {
    let wt = work_area.to_string_lossy();
    let head = crate::gitcmd::real_git(&["rev-parse", "HEAD"], &wt);
    if head.code != 0 {
        return Err(Fail::refused(format!(
            "cannot resolve git HEAD in {}: {}",
            work_area.display(),
            head.stderr.trim()
        )));
    }
    let sha = head.stdout.trim().to_string();
    if sha.len() < 7 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Fail::refused(format!(
            "unexpected git HEAD sha '{sha}' in {}",
            work_area.display()
        )));
    }
    let status = crate::gitcmd::real_git(&["status", "--porcelain"], &wt);
    if status.code != 0 {
        return Err(Fail::refused(format!(
            "git status failed in {}: {}",
            work_area.display(),
            status.stderr.trim()
        )));
    }
    let clean = status.stdout.trim().is_empty();
    Ok((clean, sha))
}

/// Record one `evidence.preflight_passed` event when a clean worktree passes
/// the task's declared `preflight_check`.
pub(crate) fn record_preflight_pass(
    dir: &Path,
    caller: &Caller,
    task: &str,
    check_name: &str,
    head_commit: &str,
    log_path: Option<String>,
) -> Result<backlot_model::event::Event, Fail> {
    let by = caller.by();
    store::append(dir, |_, _| {
        Ok::<_, Fail>(Pending {
            event: NewEvent::new(
                by.clone(),
                EventKind::EvidencePreflightPassed {
                    task: task.to_string(),
                    check_name: check_name.to_string(),
                    head_commit: head_commit.to_string(),
                    log_path: log_path.clone(),
                },
            ),
            files: Vec::new(),
        })
    })
    .map_err(Fail::from)
}

/// Raise one deduped `evidence budget exhausted` attention for `(role, req_version)`
/// when `evidence_budget_per_req` has been reached.
pub(crate) fn raise_budget_exhausted_attention(
    dir: &Path,
    role: &str,
    req_version: u32,
    used: u32,
    budget: u32,
) {
    let Ok(state) = store::load_state(dir) else {
        return;
    };
    let already_open = state.attention.iter().any(|a| {
        a.open
            && a.reason == EVIDENCE_BUDGET_EXHAUSTED
            && a.detail.contains(&format!("req v{req_version}"))
    });
    if already_open {
        return;
    }
    let _ = store::append(dir, |_, _| {
        Ok::<_, Fail>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::AttentionRaised {
                    role: role.to_string(),
                    reason: EVIDENCE_BUDGET_EXHAUSTED.to_string(),
                    detail: format!(
                        "req v{req_version} exhausted its live evidence budget ({used}/{budget}); bump req.version to rebaseline or close out without another live run"
                    ),
                    needs_user: true,
                    account: None,
                    reset_at_ms: None,
                },
            ),
            files: Vec::new(),
        })
    });
}

fn task_work_area(dir: &Path, state: &StudioState, task_id: &str) -> Result<PathBuf, Fail> {
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;
    if cfg.no_git {
        return Ok(PathBuf::from(&cfg.repo));
    }
    let role = format!("actor-{task_id}-c1");
    let wt = crate::workareas::role_dir(dir, &cfg.repo, &role, cfg.no_git);
    if wt.is_dir() {
        return Ok(wt);
    }
    Ok(PathBuf::from(&cfg.repo))
}

/// Check all 4 mechanical pre-evidence gates for `task_id`. When `raise_on_exhausted`
/// is true, hitting `evidence_budget_per_req` also raises one deduped attention.
pub(crate) fn check_ready_for_evidence(
    dir: &Path,
    state: &StudioState,
    task_id: &str,
    caller_role: &str,
    raise_on_exhausted: bool,
) -> Result<EvidenceReadiness, Fail> {
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;
    let t = state
        .tasks
        .get(task_id)
        .ok_or_else(|| Fail::refused(format!("no task '{task_id}'")))?;

    let req_v = t.requirement_version;
    let used = state.evidence_runs_used(req_v);
    if let Some(budget) = cfg.evidence_budget_per_req
        && used >= budget
    {
        if raise_on_exhausted {
            raise_budget_exhausted_attention(dir, caller_role, req_v, used, budget);
        }
        return Err(Fail::refused(format!(
            "evidence budget exhausted for req v{req_v} ({used}/{budget} live evidence runs used; bump req.version to rebaseline or close out without another live run)"
        )));
    }

    if !t.required_artifacts.is_empty() {
        crate::artifact::verify_artifact_ids(dir, state, &t.required_artifacts)?;
    }

    let wt = task_work_area(dir, state, task_id)?;
    let (clean, head_commit) = if cfg.no_git {
        (true, "0000000".to_string())
    } else {
        worktree_clean_head(&wt)?
    };
    if !clean {
        return Err(Fail::refused(format!(
            "task '{task_id}' worktree {} has uncommitted changes; commit changes and re-run preflight before running live evidence",
            wt.display()
        )));
    }

    if let Some(check_name) = t.preflight_check.as_deref()
        && !state.has_preflight_for_head(task_id, check_name, &head_commit)
    {
        let short = &head_commit[..head_commit.len().min(12)];
        return Err(Fail::refused(format!(
            "task '{task_id}' requires clean HEAD-pinned preflight '{check_name}' at commit {short}; run `backlot check-run {check_name}` first"
        )));
    }

    Ok(EvidenceReadiness {
        task: task_id.to_string(),
        requirement_version: req_v,
        head_commit,
        preflight_check: t.preflight_check.clone(),
        required_artifacts: t.required_artifacts.clone(),
        runs_used: used,
        budget: cfg.evidence_budget_per_req,
    })
}

fn resolve_task_id(caller: &Caller) -> Result<String, Fail> {
    caller
        .task
        .clone()
        .or_else(|| backlot_model::state::actor_task(&caller.role).map(str::to_string))
        .ok_or_else(|| Fail::usage("missing --task (or BACKLOT_TASK)"))
}

fn status_output(dir: &Path, json: bool) -> Result<String, Fail> {
    let state = crate::cli::load(dir)?;
    let req_v = state.requirement_version;
    let budget = state
        .studio
        .as_ref()
        .and_then(|s| s.evidence_budget_per_req);
    let used = state.evidence_runs_used(req_v);
    let remaining = state.evidence_budget_remaining(req_v);
    if json {
        return serde_json::to_string_pretty(&serde_json::json!({
            "requirement_version": req_v,
            "evidence_budget_per_req": budget,
            "runs_used": used,
            "runs_remaining": remaining,
            "preflights": state.evidence_preflights,
            "runs": state.evidence_runs,
        }))
        .map_err(|e| Fail::refused(format!("json encode: {e}")));
    }
    let budget_s = match (budget, remaining) {
        (Some(cap), Some(rem)) => format!("{used}/{cap} used ({rem} remaining)"),
        _ => format!("{used} used (unlimited)"),
    };
    let mut out = format!("req v{req_v} evidence budget: {budget_s}\n");
    if state.evidence_runs.is_empty() {
        out.push_str("no recorded evidence runs\n");
    } else {
        for r in &state.evidence_runs {
            let short = &r.head_commit[..r.head_commit.len().min(12)];
            let art = r.artifact_id.as_deref().unwrap_or("-");
            let permit = r.permit_id.as_deref().unwrap_or("-");
            out.push_str(&format!(
                "  #{} {} v{} run={} attempt={} outcome={} head={} permit={} artifact={}\n",
                r.seq,
                r.task,
                r.requirement_version,
                r.run_id,
                r.attempt,
                r.outcome,
                short,
                permit,
                art
            ));
        }
    }
    Ok(out)
}

/// CLI entrypoint for `backlot evidence check|record|status`.
pub(crate) fn run(
    common: &Common,
    env: &Env,
    base: &Path,
    cmd: &EvidenceCmd,
) -> Result<String, Fail> {
    let studio = crate::cli::studio_name(common, env)?;
    let dir = store::studio_dir(base, &studio);
    match cmd {
        EvidenceCmd::Status { json } => status_output(&dir, *json),
        EvidenceCmd::Check { json } => {
            let caller = crate::cli::caller(common, env, false)?;
            let task_id = resolve_task_id(&caller)?;
            let state = crate::cli::load(&dir)?;
            let ready = check_ready_for_evidence(&dir, &state, &task_id, &caller.role, false)?;
            if *json {
                return serde_json::to_string_pretty(&serde_json::json!({
                    "ready": true,
                    "task": ready.task,
                    "requirement_version": ready.requirement_version,
                    "head_commit": ready.head_commit,
                    "preflight_check": ready.preflight_check,
                    "required_artifacts": ready.required_artifacts,
                    "runs_used": ready.runs_used,
                    "evidence_budget_per_req": ready.budget,
                }))
                .map_err(|e| Fail::refused(format!("json encode: {e}")));
            }
            let short = &ready.head_commit[..ready.head_commit.len().min(12)];
            Ok(format!(
                "evidence ready: task {} (req v{}, HEAD {}, runs_used={}{})\n",
                ready.task,
                ready.requirement_version,
                short,
                ready.runs_used,
                ready.budget.map(|b| format!("/{b}")).unwrap_or_default()
            ))
        }
        EvidenceCmd::Record {
            run_id,
            outcome,
            permit_id,
            attempt,
            artifact_id,
            file,
            exit_code,
            note,
            json,
        } => {
            let caller = crate::cli::caller(common, env, false)?;
            let task_id = resolve_task_id(&caller)?;
            let state = crate::cli::load(&dir)?;
            let ready = check_ready_for_evidence(&dir, &state, &task_id, &caller.role, true)?;
            let resolved_artifact_id = match (artifact_id.as_deref(), file.as_deref()) {
                (Some(id), None) => {
                    let rec = crate::artifact::resolve_artifact(&state, id)?;
                    Some(rec.id.clone())
                }
                (None, Some(path)) => {
                    let rec = crate::artifact::freeze_file_into_studio(
                        &dir,
                        &caller,
                        path,
                        ArtifactKind::Evidence,
                        None,
                        Some(task_id.clone()),
                        note.clone(),
                    )?;
                    Some(rec.id)
                }
                (Some(_), Some(_)) => {
                    return Err(Fail::usage("pick either --artifact or --file, not both"));
                }
                (None, None) => None,
            };
            let next_attempt = attempt.unwrap_or_else(|| {
                let prev = state
                    .evidence_runs
                    .iter()
                    .filter(|r| r.task == task_id && r.run_id == *run_id)
                    .map(|r| r.attempt)
                    .max()
                    .unwrap_or(0);
                prev + 1
            });
            let by = caller.by();
            let req_v = ready.requirement_version;
            let head_commit = ready.head_commit.clone();
            let ev = store::append(&dir, |_, _| {
                Ok::<_, Fail>(Pending {
                    event: NewEvent::new(
                        by.clone(),
                        EventKind::EvidenceRunRecorded {
                            task: task_id.clone(),
                            requirement_version: req_v,
                            run_id: run_id.clone(),
                            permit_id: permit_id.clone(),
                            attempt: next_attempt,
                            head_commit: head_commit.clone(),
                            outcome: *outcome,
                            artifact_id: resolved_artifact_id.clone(),
                            exit_code: *exit_code,
                            note: note.clone(),
                        },
                    ),
                    files: Vec::new(),
                })
            })
            .map_err(Fail::from)?;

            let after = crate::cli::load(&dir)?;
            if let Some(budget) = ready.budget {
                let used_now = after.evidence_runs_used(req_v);
                if used_now >= budget {
                    raise_budget_exhausted_attention(&dir, &caller.role, req_v, used_now, budget);
                }
            }
            if *json {
                return serde_json::to_string_pretty(&serde_json::json!({
                    "seq": ev.seq,
                    "task": task_id,
                    "requirement_version": req_v,
                    "run_id": run_id,
                    "attempt": next_attempt,
                    "head_commit": head_commit,
                    "outcome": outcome,
                    "artifact_id": resolved_artifact_id,
                    "runs_used": after.evidence_runs_used(req_v),
                    "evidence_budget_per_req": ready.budget,
                }))
                .map_err(|e| Fail::refused(format!("json encode: {e}")));
            }
            Ok(format!(
                "recorded evidence run #{} for {} (req v{}, run={}, attempt={}, outcome={}{})\n",
                ev.seq,
                task_id,
                req_v,
                run_id,
                next_attempt,
                outcome,
                resolved_artifact_id
                    .as_deref()
                    .map(|a| format!(", artifact={a}"))
                    .unwrap_or_default()
            ))
        }
    }
}

/// Parse `backlot evidence check|record|status ...`.
pub(crate) fn parse_args(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let Some(sub) = it.next() else {
        return Err(usage("missing evidence subcommand", U_EVIDENCE));
    };
    match sub.as_str() {
        "-h" | "--help" => Ok((std::mem::take(common), Cmd::Help(U_EVIDENCE))),
        "status" => {
            let mut json = false;
            while let Some(arg) = it.next() {
                if arg == "-h" || arg == "--help" {
                    return Ok((std::mem::take(common), Cmd::Help(U_EVIDENCE)));
                }
                if common_flag(it, common, &arg, U_EVIDENCE)? {
                    continue;
                }
                if arg == "--json" {
                    json = true;
                } else {
                    return Err(usage(format!("unexpected argument '{arg}'"), U_EVIDENCE));
                }
            }
            Ok((
                std::mem::take(common),
                Cmd::Evidence(EvidenceCmd::Status { json }),
            ))
        }
        "check" => {
            let mut json = false;
            while let Some(arg) = it.next() {
                if arg == "-h" || arg == "--help" {
                    return Ok((std::mem::take(common), Cmd::Help(U_EVIDENCE)));
                }
                if common_flag(it, common, &arg, U_EVIDENCE)? {
                    continue;
                }
                if arg == "--json" {
                    json = true;
                } else {
                    return Err(usage(format!("unexpected argument '{arg}'"), U_EVIDENCE));
                }
            }
            Ok((
                std::mem::take(common),
                Cmd::Evidence(EvidenceCmd::Check { json }),
            ))
        }
        "record" => {
            let mut run_id = None;
            let mut outcome = None;
            let mut permit_id = None;
            let mut attempt = None;
            let mut artifact_id = None;
            let mut file = None;
            let mut exit_code = None;
            let mut note = None;
            let mut json = false;
            while let Some(arg) = it.next() {
                if arg == "-h" || arg == "--help" {
                    return Ok((std::mem::take(common), Cmd::Help(U_EVIDENCE)));
                }
                if common_flag(it, common, &arg, U_EVIDENCE)? {
                    continue;
                }
                match arg.as_str() {
                    "--run-id" => run_id = Some(it.value("--run-id", U_EVIDENCE)?),
                    _ if eq(&arg, "--run-id").is_some() => {
                        run_id = eq(&arg, "--run-id").map(String::from)
                    }
                    "--outcome" => {
                        let raw = it.value("--outcome", U_EVIDENCE)?;
                        outcome = Some(raw.parse::<EvidenceOutcome>().map_err(|_| {
                            usage(
                                format!(
                                    "bad --outcome '{raw}', want pass|harness-fault|external-blocked|domain-fail"
                                ),
                                U_EVIDENCE,
                            )
                        })?);
                    }
                    _ if eq(&arg, "--outcome").is_some() => {
                        let raw = eq(&arg, "--outcome").unwrap();
                        outcome = Some(raw.parse::<EvidenceOutcome>().map_err(|_| {
                            usage(
                                format!(
                                    "bad --outcome '{raw}', want pass|harness-fault|external-blocked|domain-fail"
                                ),
                                U_EVIDENCE,
                            )
                        })?);
                    }
                    "--permit" => permit_id = Some(it.value("--permit", U_EVIDENCE)?),
                    _ if eq(&arg, "--permit").is_some() => {
                        permit_id = eq(&arg, "--permit").map(String::from)
                    }
                    "--attempt" => {
                        let raw = it.value("--attempt", U_EVIDENCE)?;
                        attempt =
                            Some(raw.parse::<u32>().map_err(|_| {
                                usage(format!("bad --attempt '{raw}'"), U_EVIDENCE)
                            })?);
                    }
                    _ if eq(&arg, "--attempt").is_some() => {
                        let raw = eq(&arg, "--attempt").unwrap();
                        attempt =
                            Some(raw.parse::<u32>().map_err(|_| {
                                usage(format!("bad --attempt '{raw}'"), U_EVIDENCE)
                            })?);
                    }
                    "--artifact" => artifact_id = Some(it.value("--artifact", U_EVIDENCE)?),
                    _ if eq(&arg, "--artifact").is_some() => {
                        artifact_id = eq(&arg, "--artifact").map(String::from)
                    }
                    "--file" => file = Some(PathBuf::from(it.value("--file", U_EVIDENCE)?)),
                    _ if eq(&arg, "--file").is_some() => {
                        file = eq(&arg, "--file").map(PathBuf::from)
                    }
                    "--exit-code" => {
                        let raw = it.value("--exit-code", U_EVIDENCE)?;
                        exit_code =
                            Some(raw.parse::<i32>().map_err(|_| {
                                usage(format!("bad --exit-code '{raw}'"), U_EVIDENCE)
                            })?);
                    }
                    _ if eq(&arg, "--exit-code").is_some() => {
                        let raw = eq(&arg, "--exit-code").unwrap();
                        exit_code =
                            Some(raw.parse::<i32>().map_err(|_| {
                                usage(format!("bad --exit-code '{raw}'"), U_EVIDENCE)
                            })?);
                    }
                    "--note" => note = Some(it.value("--note", U_EVIDENCE)?),
                    _ if eq(&arg, "--note").is_some() => {
                        note = eq(&arg, "--note").map(String::from)
                    }
                    "--json" => json = true,
                    _ => return Err(usage(format!("unexpected argument '{arg}'"), U_EVIDENCE)),
                }
            }
            Ok((
                std::mem::take(common),
                Cmd::Evidence(EvidenceCmd::Record {
                    run_id: run_id.ok_or_else(|| usage("missing --run-id", U_EVIDENCE))?,
                    outcome: outcome.ok_or_else(|| usage("missing --outcome", U_EVIDENCE))?,
                    permit_id,
                    attempt,
                    artifact_id,
                    file,
                    exit_code,
                    note,
                    json,
                }),
            ))
        }
        other => Err(usage(
            format!("unknown evidence subcommand '{other}'"),
            U_EVIDENCE,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Env;
    use crate::commands::{TaskPolicyInput, append_task_new_with_policy};
    use crate::test_support::TestDir;
    use backlot_model::event::{CheckDecl, CheckOrigin};
    use backlot_model::testkit::{ev, studio_kind};

    fn git_ok(cwd: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn head_pinned_preflight_required_artifacts_and_req_budget_enforcement() {
        let dir = TestDir::new("bl-evidence-gate");
        let base = dir.path().to_path_buf();
        let repo = dir.join("repo");
        let sdir = store::studio_dir(&base, "acme");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&sdir).unwrap();
        git_ok(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("app.py"), "print('v1')\n").unwrap();
        git_ok(&repo, &["add", "app.py"]);
        git_ok(&repo, &["commit", "-m", "init"]);

        let mut init_kind = studio_kind();
        let (cand_name, actor_id) = if let EventKind::StudioCreated {
            repo: r,
            checks,
            candidates,
            ..
        } = &mut init_kind
        {
            *r = repo.to_string_lossy().into_owned();
            checks.push(CheckDecl {
                name: "offline-preflight".into(),
                run: "true".into(),
                timeout_s: 30,
                expect: None,
                min_matches: None,
                origin: CheckOrigin::Cast,
            });
            (candidates[0].name.clone(), candidates[0].actor())
        } else {
            unreachable!()
        };

        let e1 = ev(1, "user", init_kind);
        let e2 = ev(
            2,
            "user",
            EventKind::StudioPolicy {
                protected_paths: Vec::new(),
                evidence_budget_per_req: Some(1),
            },
        );
        let e3 = ev(
            3,
            "user",
            EventKind::ReqVersion {
                version: 1,
                file: "req/0003-req.md".into(),
                summary: "v1".into(),
            },
        );
        std::fs::write(
            sdir.join("events.jsonl"),
            format!(
                "{}\n{}\n{}\n",
                serde_json::to_string(&e1).unwrap(),
                serde_json::to_string(&e2).unwrap(),
                serde_json::to_string(&e3).unwrap(),
            ),
        )
        .unwrap();

        let mut dir_env = Env::default();
        dir_env.vars.insert("BACKLOT_STUDIO".into(), "acme".into());
        dir_env
            .vars
            .insert("BACKLOT_ROLE".into(), "director".into());
        dir_env.vars.insert(
            "BACKLOT_STATE_DIR".into(),
            base.to_string_lossy().into_owned(),
        );
        let dir_caller = crate::cli::caller(&Common::default(), &dir_env, false).unwrap();

        // Freeze one required input artifact.
        let src = dir.join("model.json");
        std::fs::write(&src, br#"{"m22":true}"#).unwrap();
        let frozen = crate::artifact::freeze_file_into_studio(
            &sdir,
            &dir_caller,
            &src,
            ArtifactKind::Input,
            Some("m22-input".into()),
            None,
            None,
        )
        .unwrap();

        let acc = dir.join("acc.md");
        std::fs::write(&acc, "Run smoke after offline-preflight.\n").unwrap();
        append_task_new_with_policy(
            &sdir,
            &dir_caller,
            "live smoke".into(),
            "verify".into(),
            acc,
            Vec::new(),
            false,
            TaskPolicyInput {
                preflight_check: Some("offline-preflight".into()),
                required_artifacts: vec![frozen.id.clone()],
                ..Default::default()
            },
        )
        .unwrap();

        store::append(&sdir, |_, _| {
            Ok::<_, Fail>(Pending {
                event: NewEvent::new(
                    dir_caller.by(),
                    EventKind::TaskCast {
                        task: "t1".into(),
                        candidate: cand_name.clone(),
                        actor: actor_id.clone(),
                        reason: "test".into(),
                        tier_override: false,
                        priority: None,
                    },
                ),
                files: Vec::new(),
            })
        })
        .unwrap();

        let wt1 = sdir.join("work/t1");
        git_ok(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "backlot/acme/t1",
                wt1.to_str().unwrap(),
            ],
        );

        let mut actor_env = Env {
            vars: dir_env.vars.clone(),
        };
        actor_env
            .vars
            .insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
        actor_env.vars.insert("BACKLOT_TASK".into(), "t1".into());

        // 1. Before preflight -> evidence check & ask --run --evidence both refuse!
        let err = run(
            &Common::default(),
            &actor_env,
            &base,
            &EvidenceCmd::Check { json: false },
        )
        .unwrap_err();
        assert!(
            err.message().contains("offline-preflight"),
            "{}",
            err.message()
        );
        let ask_args: Vec<String> = [
            "ask",
            "--run",
            "--evidence",
            "--why",
            "live smoke",
            "--",
            "git",
            "push",
            "origin",
            "HEAD",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let err = crate::cli::run(&ask_args, &actor_env).unwrap_err();
        assert!(
            err.message().contains("offline-preflight"),
            "ask --run --evidence should require preflight: {}",
            err.message()
        );

        // 2. Run `backlot check-run offline-preflight` on clean HEAD -> pins HEAD!
        let cr = crate::check_cmd::run(
            &Common::default(),
            &actor_env,
            &base,
            Some("offline-preflight"),
            &[],
            false,
        )
        .unwrap();
        assert!(cr.contains("preflight pinned"), "{cr}");

        // 3. Now evidence check PASSES!
        let ok = run(
            &Common::default(),
            &actor_env,
            &base,
            &EvidenceCmd::Check { json: false },
        )
        .unwrap();
        assert!(ok.contains("evidence ready"), "{ok}");

        // 4. Dirty edit invalidates readiness!
        std::fs::write(wt1.join("app.py"), "print('dirty')\n").unwrap();
        let err = run(
            &Common::default(),
            &actor_env,
            &base,
            &EvidenceCmd::Check { json: false },
        )
        .unwrap_err();
        assert!(
            err.message().contains("uncommitted changes"),
            "{}",
            err.message()
        );

        // 5. Committing a new HEAD invalidates old preflight!
        git_ok(&wt1, &["add", "app.py"]);
        git_ok(&wt1, &["commit", "-m", "v2"]);
        let err = run(
            &Common::default(),
            &actor_env,
            &base,
            &EvidenceCmd::Check { json: false },
        )
        .unwrap_err();
        assert!(
            err.message().contains("offline-preflight"),
            "{}",
            err.message()
        );

        // 6. Re-run preflight on new HEAD -> ready again!
        crate::check_cmd::run(
            &Common::default(),
            &actor_env,
            &base,
            Some("offline-preflight"),
            &[],
            false,
        )
        .unwrap();

        // 7. Record evidence run #1 (consumes budget 1/1 and raises attention).
        let rec_out = run(
            &Common::default(),
            &actor_env,
            &base,
            &EvidenceCmd::Record {
                run_id: "smoke-1".into(),
                outcome: EvidenceOutcome::HarnessFault,
                permit_id: Some("p1".into()),
                attempt: None,
                artifact_id: None,
                file: None,
                exit_code: Some(1),
                note: Some("missing initialized".into()),
                json: false,
            },
        )
        .unwrap();
        assert!(rec_out.contains("recorded evidence run"), "{rec_out}");

        // 8. Second evidence run under req v1 is REFUSED (budget 1/1 exhausted) and attention exists.
        let err = crate::cli::run(&ask_args, &actor_env).unwrap_err();
        assert!(
            err.message().contains("evidence budget exhausted"),
            "ask --run --evidence should refuse when budget exhausted: {}",
            err.message()
        );
        let err = run(
            &Common::default(),
            &actor_env,
            &base,
            &EvidenceCmd::Record {
                run_id: "smoke-2".into(),
                outcome: EvidenceOutcome::Pass,
                permit_id: None,
                attempt: None,
                artifact_id: None,
                file: None,
                exit_code: Some(0),
                note: None,
                json: false,
            },
        )
        .unwrap_err();
        assert!(
            err.message().contains("evidence budget exhausted"),
            "{}",
            err.message()
        );
        let state = store::load_state(&sdir).unwrap();
        assert!(
            state
                .attention
                .iter()
                .any(|a| a.open && a.reason == EVIDENCE_BUDGET_EXHAUSTED)
        );
    }
}
