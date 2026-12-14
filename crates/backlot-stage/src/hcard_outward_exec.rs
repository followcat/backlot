//! Non-blocking outward command execution (`CardAction::Outward`),
//! timeout escalation, cancellation reconciliation, and completion recording
//! (push-perms spec §2.3).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use backlot_model::event::OutwardOutcome;
use backlot_model::hollywood::{Card, CardAction, CardState, HollywoodKind};
use backlot_model::state::StudioState;
use hc_proto::exec::ExecParams;

use crate::checkrun::{CheckChild, LOG_CAP, PollOut};
use crate::cli::Fail;
use crate::daemon::Stage;
use crate::guard_git::GitContext;
use crate::guard_git_env::{
    has_git_override, machine_git_override, normalize_resolve, path_inside, with_git_override,
};
use crate::guard_prep::{find_real_binary, studio_role_dir};
use crate::guard_rules::{GuardVerdict, classify_with_context};
use crate::hcard::Step;
use crate::hcard_outward::{outward_stale, outward_work_roots};
use crate::hcard_outward_cwd::{
    effective_from_argv, ensure_outward_repo, normalize_lexical, reject_git_repo_overrides,
    verify_remote_outward_containment,
};
use crate::hcard_outward_env::{
    cap_tail, finish_reason, git_outward_config_env, person_exec_env, record_outward_completed,
    remote_outward_exec_env, stage_probe_env, try_record_outward_completed, write_outward_log,
};
use crate::hcard_outward_git::{is_gh_pr_merge, verify_local_git_clean};
use crate::remote_git::ExecBridge;
use crate::store;

pub(crate) const OUTWARD_TIMEOUT_MS: u64 = 120_000;
pub(crate) const OUTWARD_KILL_AFTER_MS: u64 = 5_000;

/// One in-flight outward command spawned by `Stage`.
pub(crate) struct OutwardRunning {
    pub card: u64,
    pub studio: String,
    pub source_seq: u64,
    pub argv: Vec<String>,
    pub sdir: PathBuf,
    pub child: Box<dyn CheckChild>,
    pub timeout_ms: u64,
    pub term_ms: Option<u64>,
    pub killed: bool,
    pub timed_out_flag: Option<Arc<AtomicBool>>,
}

struct RemoteOutwardChild {
    result: Arc<Mutex<Option<PollOut>>>,
    timed_out_flag: Arc<AtomicBool>,
    killed_by_stage: bool,
}

impl RemoteOutwardChild {
    fn spawn(
        machine: String,
        argv: Vec<String>,
        cwd: String,
        env: BTreeMap<String, String>,
        exec: ExecBridge,
    ) -> Result<Self, String> {
        let result = Arc::new(Mutex::new(None));
        let timed_out_flag = Arc::new(AtomicBool::new(false));
        let slot = Arc::clone(&result);
        let to_flag = Arc::clone(&timed_out_flag);
        std::thread::Builder::new()
            .name("backlot-remote-outward".into())
            .spawn(move || {
                let params = ExecParams {
                    on: Some(machine),
                    argv,
                    cwd: Some(cwd),
                    env,
                    timeout: Some((OUTWARD_TIMEOUT_MS / 1000) as f64),
                    line: None,
                    input: None,
                };
                let poll_out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    (exec)(params)
                })) {
                    Ok(Ok(exec_res)) => {
                        if exec_res.timed_out {
                            to_flag.store(true, Ordering::Relaxed);
                        }
                        let mut output = exec_res.stdout_bytes().unwrap_or_default();
                        if let Some(err) = exec_res.stderr_bytes() {
                            output.extend_from_slice(&err);
                        }
                        if exec_res.truncated {
                            output.extend_from_slice(b"\n[output truncated by hc machine.exec]\n");
                        }
                        if output.len() > LOG_CAP {
                            let drop = output.len() - LOG_CAP;
                            output.drain(..drop);
                        }
                        PollOut {
                            code: if exec_res.timed_out {
                                None
                            } else {
                                exec_res.code
                            },
                            output,
                        }
                    }
                    Ok(Err(e)) => PollOut {
                        code: None,
                        output: format!("machine.exec: {}\n", e.line()).into_bytes(),
                    },
                    Err(_) => PollOut {
                        code: None,
                        output: b"remote outward worker panicked\n".to_vec(),
                    },
                };
                let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                if guard.is_none() {
                    *guard = Some(poll_out);
                }
            })
            .map_err(|e| format!("failed to spawn remote outward worker thread: {e}"))?;
        Ok(Self {
            result,
            timed_out_flag,
            killed_by_stage: false,
        })
    }
}

impl CheckChild for RemoteOutwardChild {
    fn poll(&mut self) -> Option<PollOut> {
        let mut guard = self.result.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(out) = guard.take() {
            return Some(out);
        }
        if self.killed_by_stage {
            return Some(PollOut {
                code: None,
                output: b"timed out\n".to_vec(),
            });
        }
        None
    }

    fn term(&mut self) {
        self.timed_out_flag.store(true, Ordering::Relaxed);
    }

    fn kill(&mut self) {
        self.timed_out_flag.store(true, Ordering::Relaxed);
        self.killed_by_stage = true;
    }
}

enum PrepErr {
    Stale(String),
    Fail(String),
}

struct PreparedExec {
    bin: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    source_seq: u64,
    argv: Vec<String>,
    studio: String,
    remote_machine: Option<String>,
}

fn prepare_outward_exec(
    base: &Path,
    stage_env: &BTreeMap<String, String>,
    sdir: &Path,
    card: &Card,
    s: &StudioState,
) -> Result<PreparedExec, PrepErr> {
    let CardAction::Outward {
        studio,
        role,
        source_seq,
        argv,
        cwd: cwd_str,
        remote_url,
        ..
    } = &card.action
    else {
        return Err(PrepErr::Fail("not an outward card".into()));
    };
    if argv.is_empty() {
        return Err(PrepErr::Fail("empty outward command".into()));
    }
    let bin_name = match Path::new(&argv[0]).file_name().and_then(|n| n.to_str()) {
        Some("git") => "git",
        Some("gh") => "gh",
        _ => {
            return Err(PrepErr::Fail(format!(
                "disallowed outward command '{}'",
                argv[0]
            )));
        }
    };
    reject_git_repo_overrides(argv).map_err(PrepErr::Fail)?;
    let cfg = s
        .studio
        .as_ref()
        .ok_or_else(|| PrepErr::Fail("no studio config".into()))?;
    let (work_area, repo_root) = outward_work_roots(sdir, cfg, role).map_err(PrepErr::Fail)?;
    let cwd = Path::new(cwd_str);
    let clean_probe = stage_probe_env();
    if cfg.machine.is_none() {
        if !cwd.is_dir() {
            return Err(PrepErr::Fail(format!(
                "outward request directory '{}' does not exist; re-run from an existing directory",
                cwd.display()
            )));
        }
    } else if !has_git_override() {
        return Err(PrepErr::Fail(
            "machine outward check requires machine.exec git runner".into(),
        ));
    }
    // Where the argv spawns and where its `-C` sends it stay distinct: the
    // card runs its own argv once, and the target is resolved once here.
    let raw_eff = effective_from_argv(argv, cwd);
    let (norm_work, norm_cwd, norm_eff) = if cfg.machine.is_some() {
        (
            normalize_lexical(cwd, &work_area),
            normalize_lexical(cwd, cwd),
            normalize_lexical(cwd, &raw_eff),
        )
    } else {
        (
            normalize_resolve(cwd, &work_area),
            normalize_resolve(cwd, cwd),
            normalize_resolve(cwd, &raw_eff),
        )
    };
    if !path_inside(&norm_cwd, std::slice::from_ref(&norm_work)) {
        return Err(PrepErr::Fail("outward cwd outside role work area".into()));
    }
    if !path_inside(&norm_eff, std::slice::from_ref(&norm_work)) {
        return Err(PrepErr::Fail(
            "outward target directory outside role work area".into(),
        ));
    }
    if cfg.machine.is_some() {
        verify_remote_outward_containment(
            cwd,
            &raw_eff,
            &work_area,
            &cfg.members,
            &clean_probe,
            None,
        )
        .map_err(PrepErr::Fail)?;
    }
    ensure_outward_repo(bin_name, &norm_eff, &cfg.members, &clean_probe, None)
        .map_err(PrepErr::Fail)?;
    // Bind the approved card to the repository it named: a remote URL or a
    // pushurl that moved since proposal makes the card stale, never a push.
    let bind_ctx = GitContext::bare(&cfg.push, &norm_eff, &clean_probe);
    crate::hcard_outward_bind::execution_drift(argv, remote_url, &norm_eff, &bind_ctx)
        .map_err(PrepErr::Stale)?;
    let ctx = GitContext {
        work_area: Some(&work_area),
        repo_root: Some(&repo_root),
        members: &cfg.members,
        ..GitContext::bare(&cfg.push, cwd, &clean_probe)
    };
    let matched = classify_with_context(bin_name, &argv[1..], "", &ctx);
    match &matched.verdict {
        GuardVerdict::Card { .. } => {}
        GuardVerdict::RemoteCard { .. } => {
            return Err(PrepErr::Fail(
                "remote connection uses a remote access card".into(),
            ));
        }
        GuardVerdict::Allow => {
            return Err(PrepErr::Fail(
                "outward command no longer needs a card".into(),
            ));
        }
        GuardVerdict::Refuse { rule, .. } => {
            return Err(PrepErr::Fail(format!(
                "outward command refused by policy ({rule})"
            )));
        }
    }
    if is_gh_pr_merge(argv) {
        // A card proposed before the merge form existed carries no pinned
        // head or repository; it never runs.
        crate::hcard_outward_merge::merge_args(&argv[1..]).map_err(PrepErr::Fail)?;
    } else {
        verify_local_git_clean(&norm_eff, &clean_probe).map_err(PrepErr::Fail)?;
    }
    if let Some(reason) = backlot_model::hollywood::stale(&card.action, &card.base, Some(s)) {
        return Err(PrepErr::Stale(reason));
    }
    if let Some(reason) = outward_stale(&card.action, &card.base, Some(s)) {
        return Err(PrepErr::Stale(reason));
    }

    let bound_host = backlot_model::push_policy::remote_repo_key(remote_url).map(|(h, _)| h);

    if let Some(machine) = cfg.machine.clone() {
        return Ok(PreparedExec {
            bin: PathBuf::from(bin_name),
            args: argv[1..].to_vec(),
            cwd: cwd.to_path_buf(),
            env: remote_outward_exec_env(bin_name, bound_host.as_deref()),
            source_seq: *source_seq,
            argv: std::iter::once(bin_name.to_string())
                .chain(argv[1..].iter().cloned())
                .collect(),
            studio: studio.clone(),
            remote_machine: Some(machine),
        });
    }

    let role_bin = studio_role_dir(&base.to_string_lossy(), studio, role).join("bin");
    let mut clean_env = person_exec_env(stage_env, Some(&role_bin));
    let clean_path = clean_env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone());
    let real_bin = find_real_binary(bin_name, clean_path.as_deref(), Some(&role_bin))
        .ok_or_else(|| PrepErr::Fail(format!("real '{bin_name}' binary not found on PATH")))?;
    if bin_name == "git" {
        // A push card must not stop at an expired credential cache when the
        // person's `gh` is logged in, and must disable local hook/fsmonitor
        // execution in command scope without clobbering user `~/.gitconfig`.
        let gh = find_real_binary("gh", clean_path.as_deref(), Some(&role_bin));
        clean_env.extend(git_outward_config_env(gh.as_deref()));
    } else if let Some(host) = bound_host.as_deref()
        && !host.is_empty()
        && host != "github.com"
    {
        clean_env.push(("GH_HOST".into(), host.to_string()));
    }

    Ok(PreparedExec {
        bin: real_bin,
        args: argv[1..].to_vec(),
        cwd: cwd.to_path_buf(),
        env: clean_env,
        source_seq: *source_seq,
        argv: argv.clone(),
        studio: studio.clone(),
        remote_machine: None,
    })
}

impl Stage {
    fn preflight_outward_done(&self, card: &Card, s: &StudioState) -> Option<Step> {
        if self.outward_running.borrow().contains_key(&card.seq) {
            return Some(Step::InFlight);
        }
        s.outward_completions
            .iter()
            .rev()
            .find(|c| c.card == card.seq)
            .map(|prev| match prev.outcome {
                OutwardOutcome::Succeeded => Step::Done,
                OutwardOutcome::Stale => Step::Stale(prev.output_tail.clone()),
                OutwardOutcome::Failed | OutwardOutcome::TimedOut | OutwardOutcome::Denied => {
                    Step::Fail(prev.output_tail.clone())
                }
            })
    }

    fn finish_prepared_outward(
        &self,
        sdir: &Path,
        card: &Card,
        source_seq: u64,
        prep_res: Result<PreparedExec, PrepErr>,
        now_ms: u64,
    ) -> Step {
        let prep = match prep_res {
            Ok(p) => p,
            Err(PrepErr::Stale(reason)) => {
                record_outward_completed(
                    sdir,
                    card.seq,
                    source_seq,
                    OutwardOutcome::Stale,
                    None,
                    reason.clone(),
                    None,
                );
                return Step::Stale(reason);
            }
            Err(PrepErr::Fail(reason)) => {
                record_outward_completed(
                    sdir,
                    card.seq,
                    source_seq,
                    OutwardOutcome::Failed,
                    None,
                    reason.clone(),
                    None,
                );
                return Step::Fail(reason);
            }
        };
        if let Some(machine) = prep.remote_machine {
            let child = match RemoteOutwardChild::spawn(
                machine,
                prep.argv.clone(),
                prep.cwd.to_string_lossy().into_owned(),
                prep.env.into_iter().collect(),
                self.exec_bridge.clone(),
            ) {
                Ok(c) => c,
                Err(reason) => {
                    record_outward_completed(
                        sdir,
                        card.seq,
                        source_seq,
                        OutwardOutcome::Failed,
                        None,
                        reason.clone(),
                        None,
                    );
                    return Step::Fail(reason);
                }
            };
            let timed_out_flag = Some(Arc::clone(&child.timed_out_flag));
            self.outward_running.borrow_mut().insert(
                card.seq,
                OutwardRunning {
                    card: card.seq,
                    studio: prep.studio,
                    source_seq: prep.source_seq,
                    argv: prep.argv,
                    sdir: sdir.to_path_buf(),
                    child: Box::new(child),
                    timeout_ms: now_ms.saturating_add(OUTWARD_TIMEOUT_MS),
                    term_ms: None,
                    killed: false,
                    timed_out_flag,
                },
            );
            return Step::InFlight;
        }
        match (self.spawn_outward)(&prep.bin, &prep.args, &prep.cwd, &prep.env) {
            Ok(child) => {
                self.outward_running.borrow_mut().insert(
                    card.seq,
                    OutwardRunning {
                        card: card.seq,
                        studio: prep.studio,
                        source_seq: prep.source_seq,
                        argv: prep.argv,
                        sdir: sdir.to_path_buf(),
                        child,
                        timeout_ms: now_ms.saturating_add(OUTWARD_TIMEOUT_MS),
                        term_ms: None,
                        killed: false,
                        timed_out_flag: None,
                    },
                );
                Step::InFlight
            }
            Err(reason) => {
                record_outward_completed(
                    sdir,
                    card.seq,
                    source_seq,
                    OutwardOutcome::Failed,
                    None,
                    reason.clone(),
                    None,
                );
                Step::Fail(reason)
            }
        }
    }

    /// Validate and spawn one applied `CardAction::Outward` synchronously
    /// (safe for hub studios and non-current-thread callers).
    #[cfg(test)]
    pub(crate) fn start_outward_card(
        &self,
        sdir: &Path,
        card: &Card,
        s: &StudioState,
        now_ms: u64,
    ) -> Step {
        if let Some(step) = self.preflight_outward_done(card, s) {
            return step;
        }
        let source_seq = match &card.action {
            CardAction::Outward { source_seq, .. } => *source_seq,
            _ => return Step::Fail("not an outward card".into()),
        };
        let prep_res = match s.studio.as_ref().and_then(|c| c.machine.clone()) {
            Some(m) => {
                let runner = machine_git_override(self.exec_bridge.clone(), m);
                with_git_override(runner, || {
                    prepare_outward_exec(&self.base, &self.env_vars, sdir, card, s)
                })
            }
            None => prepare_outward_exec(&self.base, &self.env_vars, sdir, card, s),
        };
        self.finish_prepared_outward(sdir, card, source_seq, prep_res, now_ms)
    }

    /// Async outward card starter for [`Stage::hollywood`]: offloads machine
    /// preflight checks onto `spawn_blocking` so `current_thread` pumps keep
    /// driving `machine.exec{on}` replies.
    pub(crate) async fn start_outward_card_async(
        &self,
        sdir: &Path,
        card: &Card,
        s: &StudioState,
        now_ms: u64,
    ) -> Step {
        if let Some(step) = self.preflight_outward_done(card, s) {
            return step;
        }
        let source_seq = match &card.action {
            CardAction::Outward { source_seq, .. } => *source_seq,
            _ => return Step::Fail("not an outward card".into()),
        };
        let prep_res = match s.studio.as_ref().and_then(|c| c.machine.clone()) {
            Some(m) => {
                let base_in = self.base.clone();
                let env_in = self.env_vars.clone();
                let sdir_in = sdir.to_path_buf();
                let card_in = card.clone();
                let s_in = s.clone();
                let exec = self.exec_bridge.clone();
                match tokio::task::spawn_blocking(move || {
                    let runner = machine_git_override(exec, m);
                    with_git_override(runner, || {
                        prepare_outward_exec(&base_in, &env_in, &sdir_in, &card_in, &s_in)
                    })
                })
                .await
                {
                    Ok(res) => res,
                    Err(e) => Err(PrepErr::Fail(format!("outward prep task: {e}"))),
                }
            }
            None => prepare_outward_exec(&self.base, &self.env_vars, sdir, card, s),
        };
        self.finish_prepared_outward(sdir, card, source_seq, prep_res, now_ms)
    }

    /// Non-blocking poll across all in-flight outward child processes;
    /// records `outward.completed`, writes `outward/c<n>.log`, and updates
    /// Hollywood's card state once each finishes.
    pub(crate) fn poll_outward_running(&self, hdir: &Path, now_ms: u64) -> Result<(), Fail> {
        let current = std::mem::take(&mut *self.outward_running.borrow_mut());
        let mut still = BTreeMap::new();
        let mut finished: Vec<(OutwardRunning, PollOut)> = Vec::new();
        for (card_id, mut run) in current {
            if let Some(out) = run.child.poll() {
                finished.push((run, out));
                continue;
            }
            if now_ms >= run.timeout_ms {
                match run.term_ms {
                    None => {
                        run.child.term();
                        run.term_ms = Some(now_ms);
                    }
                    Some(t) if now_ms >= t.saturating_add(OUTWARD_KILL_AFTER_MS) && !run.killed => {
                        run.child.kill();
                        run.killed = true;
                    }
                    _ => {}
                }
            }
            still.insert(card_id, run);
        }
        *self.outward_running.borrow_mut() = still;

        if !finished.is_empty() {
            // A card that was cancelled while its child ran still gets
            // its real outcome recorded; only an `applied` card can take
            // the Hollywood event that closes it.
            self.hrefresh(hdir);
        }
        // Pass 1: persist logs and studio `outward.completed` for EVERY
        // finished item before attempting Hollywood ledger appends, so an
        // append failure on one card never drops other completions or lets a
        // later tick re-spawn a command that already ran (`preflight_outward_done`
        // reads `outward.completed`).
        let mut settled = Vec::with_capacity(finished.len());
        for (run, out) in finished {
            let timed_out = run.term_ms.is_some()
                || run
                    .timed_out_flag
                    .as_ref()
                    .is_some_and(|f| f.load(Ordering::Relaxed));
            let outcome = if out.code == Some(0) {
                OutwardOutcome::Succeeded
            } else if timed_out {
                OutwardOutcome::TimedOut
            } else {
                OutwardOutcome::Failed
            };
            let log_file = write_outward_log(&run.sdir, run.card, &out.output);
            let tail = cap_tail(&out.output);
            if let Err(err) = try_record_outward_completed(
                &run.sdir,
                run.card,
                run.source_seq,
                outcome,
                out.code,
                tail.clone(),
                log_file,
            ) {
                crate::stagelog::stage_log!("{err}");
            }
            settled.push((run, outcome, out.code, tail));
        }
        // Pass 2: close each finished Hollywood card independently; collect
        // any error instead of aborting the loop on the first failure.
        let mut first_err: Option<Fail> = None;
        for (run, outcome, code, tail) in settled {
            let still_applied = self
                .hstate
                .borrow()
                .cards
                .get(&run.card)
                .is_some_and(|c| c.state == CardState::Applied);
            if !still_applied {
                crate::stagelog::stage_log!(
                    "card c{} outward outcome after cancellation: {outcome:?}",
                    run.card
                );
                continue;
            }
            let kind = match outcome {
                OutwardOutcome::Succeeded => HollywoodKind::CardDone {
                    card: run.card,
                    note: format!("{} (exit 0)", run.argv.join(" ")),
                },
                _ => HollywoodKind::CardFailed {
                    card: run.card,
                    reason: finish_reason(outcome, code, &tail),
                },
            };
            match self.happend(hdir, kind) {
                Ok(_) => self.hrefresh(hdir),
                Err(e) => {
                    crate::stagelog::stage_log!(
                        "card c{} hollywood close failed: {e:?}",
                        run.card
                    );
                    first_err.get_or_insert(e);
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Ensure every cancelled outward card without an in-flight child
    /// records one `OutwardCompleted { outcome: Denied }` event in its
    /// studio ledger. A child this stage still holds is left alone: its
    /// real `Succeeded`/`Failed`/`TimedOut` outcome is the record.
    pub(crate) fn reconcile_cancelled_outward(&self) {
        let cancelled: Vec<(u64, String, u64, String)> = self
            .hstate
            .borrow()
            .cards
            .values()
            .filter(|c| c.state == CardState::Cancelled)
            .filter_map(|c| match &c.action {
                CardAction::Outward {
                    studio, source_seq, ..
                }
                | CardAction::RemoteAccess {
                    studio, source_seq, ..
                } => Some((c.seq, studio.clone(), *source_seq, c.detail.clone())),
                _ => None,
            })
            .collect();
        for (card_id, studio, source_seq, detail) in cancelled {
            if !crate::cli::valid_studio_name(&studio) {
                continue;
            }
            let sdir = store::studio_dir(&self.base, &studio);
            if !sdir.join("events.jsonl").is_file() {
                continue;
            }
            let Ok(sstate) = store::load_state(&sdir) else {
                continue;
            };
            if sstate.finished.is_some() || sstate.has_outward_completion(card_id) {
                continue;
            }
            // A child this stage still holds finishes on its own: dropping
            // or killing it would replace its real Succeeded/Failed/TimedOut
            // outcome with `Denied`, which is exactly what a person would
            // read as "nothing ran".
            if self.outward_running.borrow().contains_key(&card_id) {
                continue;
            }
            let tail = if detail.trim().is_empty() {
                "cancelled by user".into()
            } else {
                detail
            };
            record_outward_completed(
                &sdir,
                card_id,
                source_seq,
                OutwardOutcome::Denied,
                None,
                tail,
                None,
            );
        }
    }
}

#[cfg(test)]
mod review_tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::checkrun::CheckChild;

    use super::RemoteOutwardChild;

    #[test]
    fn m09_remote_outward_child_catches_worker_panic_without_poisoning() {
        let panicking: crate::remote_git::ExecBridge = Arc::new(|_params| {
            panic!("simulated remote bridge panic");
        });
        let mut child = RemoteOutwardChild::spawn(
            "worker-a".into(),
            vec!["git".into(), "push".into()],
            "/work".into(),
            BTreeMap::new(),
            panicking,
        )
        .expect("worker thread spawns");
        let start = Instant::now();
        let out = loop {
            if let Some(out) = child.poll() {
                break out;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "panicking worker never settled"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(out.code, None);
        let text = String::from_utf8_lossy(&out.output);
        assert!(text.contains("panicked"), "{text}");
    }
}
