//! The per-role screen sample: classify the visible screen into the
//! `work` map for the summary and the send gate's stability track,
//! then hand the same text to the attention-episode passes — the
//! `permission prompt` episode in `permission.rs`, the `stalled` one
//! in `stall.rs`, the `rate limited` and `agent error` ones in
//! `limits.rs`, and the `connection error` one in `connerr.rs`.

use std::path::Path;

use backlot_model::event::EventKind;
use backlot_model::state::StudioState;
use hc_proto::client::CallError;

use crate::cli::Fail;
use crate::daemon::Stage;
use crate::reconcile::LiveTerminal;
use crate::runners;
use crate::signals;
use crate::store::{self, StoreError};
use crate::watch::work_due;

/// What a live role's samples need: its ledger view, its identity
/// and its terminal — bundled so the pass stays readable.
pub(crate) struct Watched<'a> {
    pub dir: &'a Path,
    pub state: &'a StudioState,
    pub role: &'a str,
    pub runner: &'a str,
    pub term: &'a LiveTerminal,
}

/// What one `attention.raised` carries: the role and reason, the
/// screen it saves, the S9b flag, and a `PermissionRequest`
/// signal's JSON binding it (S9f) when the raise came from one.
pub(crate) struct Raise<'a> {
    pub dir: &'a Path,
    pub role: &'a str,
    pub reason: &'static str,
    pub text: &'a str,
    pub needs_user: bool,
    pub bound: Option<String>,
    pub account: Option<String>,
    pub reset_at_ms: Option<u64>,
}

impl Stage {
    /// Classify any newly observed `role.progress` line once against
    /// whether `role`'s live runner state was `Working` when written.
    pub(crate) fn observe_progress(
        &self,
        studio: &str,
        state: &backlot_model::state::StudioState,
        role: &str,
        was_working: bool,
    ) {
        let Some(last) = state.last_by_role.get(role) else {
            return;
        };
        if last.kind != "role.progress" {
            return;
        }
        let pair = (studio.to_string(), role.to_string());
        let mut seen = self.seen_progress_seq.borrow_mut();
        if seen.get(&pair).is_some_and(|&s| last.seq <= s) {
            return;
        }
        seen.insert(pair.clone(), last.seq);
        if was_working {
            self.working_progress
                .borrow_mut()
                .insert(pair, last.clone());
        }
    }

    /// Read one live role's visible screen into the `work` map, at
    /// most once a second per role. A refused read — the terminal
    /// raced away — keeps the last value. The same text feeds the
    /// D9 episode and approval pass.
    pub(crate) async fn sample_work(
        &self,
        studio: &str,
        w: &Watched<'_>,
        now_ms: u64,
    ) -> Result<(), Fail> {
        let machine_name = w.state.studio.as_ref().and_then(|s| s.machine.as_deref());
        if self.is_machine_down(machine_name) {
            return Ok(());
        }
        let pair = (studio.to_string(), w.role.to_string());
        self.role_cwd
            .borrow_mut()
            .insert(pair.clone(), w.term.cwd.clone());
        if !work_due(self.work_looked.borrow().get(&pair).copied(), now_ms) {
            return Ok(());
        }
        let read_res = self.driver.read(&self.client, &w.term.address).await;
        self.observe_machine_call(machine_name, &read_res, now_ms);
        let text = match read_res {
            Ok(r) => r.text,
            Err(CallError::Rpc(_)) => return Ok(()),
            Err(e) => return Err(Fail::call(e)),
        };
        self.work_looked.borrow_mut().insert(pair.clone(), now_ms);
        // Signals first (S9f): the last state-mapping line the
        // role's own session sent is its state; the screen answers
        // when the session sent nothing — every other runner, and
        // any session with no signal yet. The pending request is
        // the same tail's first non-Notification line — a
        // `permission_prompt` notification is the same prompt's
        // six-second chime, never a new prompt — minus the
        // requests the ledger says this stage already answered:
        // their prompt is gone but no hook line comes until the
        // tool's own, so they read Working meanwhile.
        let session = w
            .state
            .roles
            .get(w.role)
            .and_then(|r| r.session_id.as_deref());
        // A hub role's signals tail is a local byte window; a machine
        // role's comes through `machine.exec ["tail", "-c", …]` (B4 slice
        // 4), run off-thread because the exec bridge blocks. A timed-out
        // read keeps the last known tail (never a fresh empty file).
        let machine = w.state.studio.as_ref().and_then(|s| s.machine.clone());
        let base = w.state.studio.as_ref().and_then(|s| s.worker_dir.clone());
        let signal_tail: Option<String> = match (&machine, &base, session) {
            (Some(name), Some(base), Some(_)) => {
                let sig_rel = format!("roles/{}/signals.jsonl", w.role);
                let sig_path = format!("{}/{}", base.trim_end_matches('/'), sig_rel);
                let unavail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let exec = self.tracked_exec_bridge(unavail.clone());
                let machine_name = name.clone();
                let read = tokio::task::spawn_blocking(move || {
                    signals::tail_remote(&exec, &machine_name, &sig_path)
                })
                .await
                .ok();
                if unavail.load(std::sync::atomic::Ordering::Relaxed) {
                    self.mark_machine_down(Some(name), now_ms);
                    return Ok(());
                }
                match read {
                    Some(signals::RemoteTail::Text(t)) => {
                        self.machine_tail
                            .borrow_mut()
                            .insert(pair.clone(), t.clone());
                        Some(t)
                    }
                    // Keep the last tail: a timeout or truncation must not
                    // read as an empty file and raise a false `working`.
                    _ => self.machine_tail.borrow().get(&pair).cloned(),
                }
            }
            (_, _, Some(_)) => Some(signals::tail(&signals::signals_path(w.dir, w.role))),
            _ => None,
        };
        let (signal, request, signal_state) = session
            .zip(signal_tail.as_deref())
            .map(|(sid, tail)| {
                let answered = signals::answered_requests(w.dir, w.state, w.role);
                (
                    signals::last_work(tail, sid),
                    signals::pending_request(tail, sid, &answered),
                    signals::state(tail, sid, &answered),
                )
            })
            .unwrap_or((None, None, None));
        // A Stop or StopFailure hook is the turn end (AD-3). Usage is
        // append-only and idempotent because the same tail is resampled
        // while the role idles; unsupported or unreadable runners simply
        // leave no record, which metrics reports as null rather than zero.
        // A trailing idle_prompt notification is a chime, not a new turn,
        // so capture reads the newest non-Notification signal instead.
        let turn_end = session
            .zip(signal_tail.as_deref())
            .and_then(|(sid, tail)| signals::last_non_notification(tail, sid));
        if machine.is_none()
            && let Some(sig) = &turn_end
            && matches!(sig.event.as_str(), "Stop" | "StopFailure")
            && let Some(sid) = session
            && let Some(home) = self.env_vars.get("HOME").map(std::path::Path::new)
            && self.usage_stop.borrow().get(&pair).copied() != Some(sig.ts_ms)
        {
            let fallback_model = w
                .state
                .roles
                .get(w.role)
                .and_then(|r| r.actor.as_ref())
                .map_or("", |a| a.model.as_str());
            let settled = crate::usage_readers::append_turn_usage(
                w.dir,
                w.role,
                w.runner,
                home,
                &w.term.cwd,
                sid,
                fallback_model,
                sig.ts_ms,
            );
            // An incomplete read leaves the stop unmarked so a flush retry
            // can capture it; only a settled turn skips later resamples.
            if settled {
                self.usage_stop.borrow_mut().insert(pair.clone(), sig.ts_ms);
            }
        }
        match &signal {
            Some(s) => self
                .last_signal
                .borrow_mut()
                .insert(pair.clone(), s.clone()),
            None => self.last_signal.borrow_mut().remove(&pair),
        };
        // Structured state sits between the signal and the screen
        // (S12d): a core that reports — natively or through screen
        // inference — is believed ahead of the stage's own read;
        // an interrupt marker on screen or a stale Working signal past
        // SIGNAL_STALE_MS on a trustworthy idle core + waiting screen
        // ends the turn, while `Blocked` from any source still wins.
        let screen_work = runners::work_state(w.runner, &text);
        let interrupted = signals::note_role_interrupt(
            &self.interrupt_track,
            &pair,
            w.runner,
            &text,
            signal.as_ref(),
            signal_state,
        );
        let work = signals::combine(&signals::WorkInputs {
            runner: w.runner,
            signal: signal_state,
            signal_ts_ms: signal.as_ref().map(|s| s.ts_ms),
            interrupted,
            structured: crate::signin::effective_structured(w.runner, w.term, &text),
            screen: screen_work,
            now_ms,
        });
        let prev_work = self.work.borrow().get(&pair).copied();
        let was_working = prev_work == Some(backlot_model::summary::Work::Working)
            || work == backlot_model::summary::Work::Working;
        self.observe_progress(studio, w.state, w.role, was_working);
        self.work.borrow_mut().insert(pair.clone(), work);
        // `pi` and `omp` use `{pi,omp}-signals.jsonl` instead of `signals.jsonl`,
        // so they have no `Stop` hook above. Sync their per-role session JSONL
        // whenever the role reaches `Waiting` and the session file changed on disk.
        if machine.is_none()
            && matches!(w.runner, "pi" | "omp")
            && work == backlot_model::summary::Work::Waiting
            && let Some(sid) = session
            && let Some(stamp) = crate::usage_pi::session_stamp_for(w.dir, w.role, w.runner, sid)
            && self.usage_stop.borrow().get(&pair).copied() != Some(stamp)
        {
            let fallback_model = w
                .state
                .roles
                .get(w.role)
                .and_then(|r| r.actor.as_ref())
                .map_or("", |a| a.model.as_str());
            if crate::usage_pi::sync_session_usage(w.dir, w.role, w.runner, sid, fallback_model) {
                self.usage_stop.borrow_mut().insert(pair.clone(), stamp);
            }
        }
        // The send gate's screen-stability track — same screen, same
        // `same_since`; a new screen resets the window.
        let prev = self.screens.borrow().get(&pair).cloned();
        self.screens.borrow_mut().insert(
            pair.clone(),
            crate::deliver::Screen::note(prev.as_ref(), text.clone(), now_ms),
        );
        self.permission(studio, w, work, &text, request.as_ref(), now_ms)
            .await?;
        self.question(studio, w, work, &text, request.as_ref(), now_ms)
            .await?;
        self.signin(studio, w, &text, now_ms).await?;
        self.stall(studio, w, work, now_ms).await?;
        self.rate_limit(studio, w, &text, screen_work, now_ms)
            .await?;
        self.connection_error(studio, w, &text, screen_work, now_ms)
            .await?;
        self.check_ask_answered(
            studio,
            w.dir,
            w.state,
            w.role,
            w.runner,
            session,
            signal_tail.as_deref(),
            work,
        )?;
        if w.role == "producer" {
            self.check_design_capture(
                studio,
                w.dir,
                w.state,
                w.runner,
                session,
                signal_tail.as_deref(),
                work,
            )?;
        }
        Ok(())
    }

    /// `attention.raised` with the screen saved to
    /// `attention/<seq>.txt` via the append's own file copy — the
    /// seq is only known inside the lock, so `detail` builds from
    /// it. `raise.bound` is a PermissionRequest signal's JSON,
    /// saved to `attention/<seq>.signal` for the approve-time
    /// compare (S9f); `raise.needs_user` marks a `permission
    /// prompt` the director may not answer (S9b).
    pub(crate) async fn raise_attention(
        &self,
        raise: Raise<'_>,
        detail: impl Fn(u64) -> String + 'static,
    ) -> Result<(), Fail> {
        let (dir, role) = (raise.dir, raise.role);
        if !dir.join("events.jsonl").is_file() {
            return Err(Fail::refused("studio archived"));
        }
        let scratch = dir.join("attention").join(format!(".new-{role}"));
        std::fs::create_dir_all(dir.join("attention"))
            .map_err(|e| Fail::refused(format!("attention file: {e}")))?;
        std::fs::write(&scratch, raise.text)
            .map_err(|e| Fail::refused(format!("attention file: {e}")))?;
        let bound_scratch = raise
            .bound
            .map(|b| {
                let path = dir.join("attention").join(format!(".new-{role}.signal"));
                std::fs::write(&path, b).map(|_| path)
            })
            .transpose()
            .map_err(|e| Fail::refused(format!("attention file: {e}")))?;
        let role_key = role.to_string();
        let pending_scratch = scratch.clone();
        let pending_bound = bound_scratch.clone();
        let needs_user = raise.needs_user;
        let reason = raise.reason;
        let account = raise.account;
        let reset_at_ms = raise.reset_at_ms;
        let result = store::append(dir, move |_, seq| {
            let mut files = vec![crate::store::PendingFile {
                src: pending_scratch,
                dest: format!("attention/{seq}.txt"),
                append: None,
            }];
            if let Some(src) = pending_bound.clone() {
                files.push(crate::store::PendingFile {
                    src,
                    dest: format!("attention/{seq}.signal"),
                    append: None,
                });
            }
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: backlot_model::NewEvent::new(
                    backlot_model::EventBy::role("stage"),
                    EventKind::AttentionRaised {
                        role: role_key.clone(),
                        reason: reason.into(),
                        detail: detail(seq),
                        needs_user,
                        account: account.clone(),
                        reset_at_ms,
                    },
                ),
                files,
            })
        });
        let _ = std::fs::remove_file(&scratch);
        if let Some(p) = &bound_scratch {
            let _ = std::fs::remove_file(p);
        }
        result.map_err(|e| match e {
            StoreError::Io(e) => Fail::refused(format!("append: {e}")),
            StoreError::Corrupt(c) => Fail::refused(format!("{c}")),
            StoreError::Refused(r) => Fail::refused(format!("{r}")),
            StoreError::Build(_) => unreachable!("the build closure cannot fail"),
        })?;
        Ok(())
    }
}
