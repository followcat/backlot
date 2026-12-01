//! The unified stall rule (D4): a live, eligible role stalls when none of
//! the six liveness sources in [`crate::liveness::Evidence`] moved within
//! `stall_limit_s` (3x when the deepest descendant is waiting on a kernel inode
//! lock). An actor only stalls on a `running` task (`working` and `waiting`
//! both count); fixed roles stall only while `working`; `blocked` never stalls.

use backlot_model::event::{EventKind, LOOPING, NO_PROGRESS, STALLED};
use backlot_model::state::{Attention, StudioState, TaskStatus, actor_task};
use backlot_model::summary::Work;

use crate::act::record;
use crate::cli::Fail;
use crate::liveness::{Evidence, ObserveInput};
use crate::liveness_diff::role_work_roots;
use crate::render::age_short;
use crate::sample::{Raise, Watched};

/// Whether `(role, task, work)` is currently eligible to accumulate stall
/// silence (`blocked` never counts).
pub(crate) fn eligible(role: &str, task: Option<TaskStatus>, work: Work) -> bool {
    if work == Work::Blocked {
        return false;
    }
    match actor_task(role) {
        Some(_) => {
            task == Some(TaskStatus::Running) && matches!(work, Work::Working | Work::Waiting)
        }
        None => work == Work::Working,
    }
}

/// Whether `evidence` indicates `role` is stalled at `now_ms` under `limit_ms`.
#[cfg(test)]
pub(crate) fn stalled(
    role: &str,
    task: Option<TaskStatus>,
    work: Work,
    evidence: &Evidence,
    now_ms: u64,
    limit_ms: u64,
) -> bool {
    eligible(role, task, work) && evidence.is_stalled(now_ms, limit_ms)
}

/// The role's open `stalled` attention, when it has one.
pub fn open_stall<'s>(state: &'s StudioState, role: &str) -> Option<&'s Attention> {
    state
        .open_attention()
        .find(|a| a.role == role && a.reason == STALLED)
}

/// Who a `stalled` attention notices: an actor's task reviewer —
/// the producer on a producer cast, the director otherwise and on a
/// task already gone — the producer for the writer and the
/// director, and for the producer itself a live director, which gets
/// an informational word so it does not wait on a producer that cannot
/// answer. The producer's own problem is the user's (or Hollywood's)
/// to resolve; nobody else in the studio can restart it. A studio
/// whose director is not live leaves the panel and `backlot status` as
/// the only surfaces.
pub fn notice_to(state: &StudioState, attention: &Attention) -> Option<String> {
    if let Some(task) = actor_task(&attention.role) {
        return Some(
            state
                .tasks
                .get(task)
                .map(crate::notices::reviewer_for)
                .unwrap_or_else(|| "director".into()),
        );
    }
    if attention.role == "producer" {
        return director_live(state).then(|| "director".into());
    }
    Some("producer".into())
}

/// Whether the ledger's director is live — the one role a producer
/// problem can inform without pretending the studio can restart it.
fn director_live(state: &StudioState) -> bool {
    state.roles.get("director").is_some_and(|r| r.live)
}

/// The `stalled` notice body: the role, the duration the raise
/// recorded, the saved screen and the ways on — a `tell` nudge for
/// any role, abandon-or-recast for an actor. A producer's stall names
/// the one way on: it cannot be restarted from inside the studio.
pub fn notice_body(attention: &Attention, screen_file: &str) -> String {
    if attention.role == "producer" {
        return format!(
            "# producer stalled\n\n`producer` is not moving — {}. The screen is at `{screen_file}` — read it before acting.\n\nThe director cannot restart the producer: only the user (or Hollywood) can intervene. The studio waits meanwhile; no command here revives it.\n",
            attention.detail,
        );
    }
    let ways = match actor_task(&attention.role) {
        Some(id) => format!(
            "\n- `backlot task abandon --task {id} --reason <reason>` and a new task, or recast with `backlot cast --task {id} --actor <name> --reason <reason>`"
        ),
        None => String::new(),
    };
    format!(
        "# {} stalled\n\n`{}` is not moving — {}. The screen is at `{screen_file}` — read it before acting.\n\nWays on:\n\n- `backlot tell {} --file <file>` to nudge it{ways}\n",
        attention.role, attention.role, attention.detail, attention.role,
    )
}

impl crate::daemon::Stage {
    /// Update `role`'s D4 liveness evidence on the sample just stored, clear an
    /// open `stalled` attention if any evidence moved, or raise one once no
    /// source moved for `stall_limit_s` (3x on kernel inode lock waits).
    pub(crate) async fn stall(
        &self,
        studio: &str,
        w: &Watched<'_>,
        work: Work,
        now_ms: u64,
    ) -> Result<(), Fail> {
        let (dir, state, role) = (w.dir, w.state, w.role);
        let machine = state.studio.as_ref().and_then(|s| s.machine.as_deref());
        if self.is_machine_down(machine) {
            return Ok(());
        }
        let floor_ms = self.line_up_since(machine);
        let pair = (studio.to_string(), role.to_string());
        self.check_looping_alert(dir, state, role, now_ms, floor_ms)?;
        let Some(screen) = self.screens.borrow().get(&pair).cloned() else {
            return Ok(());
        };
        let signal = self.last_signal.borrow().get(&pair).cloned();
        let task = actor_task(role)
            .and_then(|id| state.tasks.get(id))
            .map(|t| t.status);
        let is_eligible = eligible(role, task, work);
        let local_machine = self.is_local && !w.term.address.contains('/');
        // A role on another machine (B4): no hub `/proc`, but its work
        // area is sampled through `machine.exec`, so the status-hash (and
        // HEAD) source still moves and can clear a stall on its own.
        let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
        let worker_dir = state.studio.as_ref().and_then(|s| s.worker_dir.clone());
        let work_area_remote = !local_machine && machine.is_some();
        let work_roots = if local_machine {
            role_work_roots(dir, state, role)
        } else if work_area_remote {
            match &worker_dir {
                Some(base) => crate::liveness_work::machine_role_work_roots(base, state, role),
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let terminal_working = w.term.status.as_ref().is_some_and(|s| s.state == "working");
        let input = ObserveInput {
            now_ms,
            runner: w.runner,
            eligible: is_eligible,
            raw_screen: &screen.text,
            raw_same_since_ms: screen.same_since_ms,
            signal: signal.as_ref(),
            terminal_working,
            activity_revision: w.term.activity_revision,
            local_machine,
            work_area_remote,
            pid: w.term.pid,
            work_roots: &work_roots,
            ledger: state.last_by_role.get(role),
        };

        // A machine role's work area is sampled through `machine.exec` on
        // the machine. The git seam is blocking and the stage runtime is
        // current-thread, so the sample runs off-thread and its snapshot is
        // fed to the evidence track through a fixed reader; no `/proc`, and
        // no `.git/index` mtime (the audit's rule, §1.8).
        let mut remote_snap: Option<crate::liveness_work::WorkAreaSnap> = None;
        if work_area_remote && !work_roots.is_empty() {
            let exec = self.exec_bridge.clone();
            let machine_name = machine.clone().unwrap_or_default();
            let roots = work_roots.clone();
            remote_snap = tokio::task::spawn_blocking(move || {
                let remote = crate::driver::HcRemoteDriver::with_exec(
                    machine_name,
                    crate::driver::shared_git(),
                    exec,
                );
                let mut runner = remote.owned_git();
                crate::liveness_work::machine_work_area(&roots, true, &mut *runner)
            })
            .await
            .ok();
        }
        let remote_read: Box<crate::liveness_work::WorkAreaRead> = match remote_snap.clone() {
            Some(snap) => Box::new(move |_, _, _| snap.clone()),
            None => Box::new(crate::liveness_work::machine_work_area),
        };
        let work_read: &crate::liveness_work::WorkAreaRead = if work_area_remote {
            &*remote_read
        } else {
            &*self.work_area_read
        };

        let limit_ms = state.stall_limit_ms(role);
        let open = open_stall(state, role);
        let (cleared_action, raise_snap, work_change_ms, blocked_intervals) = {
            // The git runner lives only inside this block: a machine role's
            // snapshot is precomputed so its reader ignores the runner; a
            // hub role uses the stage's shared local one (so a test's
            // replacement reaches it). Dropped before any await below.
            let mut local = self.git_runner();
            let mut noop = |_: &[&str], _: &str| crate::workareas::GitOut {
                code: -1,
                stdout: String::new(),
                stderr: "unused".into(),
            };
            let git: &mut crate::workareas::GitRun<'static> = if work_area_remote {
                &mut noop
            } else {
                &mut **local
            };
            let mut map = self.liveness.borrow_mut();
            let ev = map
                .entry(pair.clone())
                .and_modify(|e| {
                    e.observe(&input, &*self.proc_read, work_read, git);
                })
                .or_insert_with(|| Evidence::new(&input, &*self.proc_read, work_read, git));
            ev.record_work(now_ms, work == Work::Blocked);
            let change_ms = ev.work_area_change_ms();
            let blocked = ev.blocked_intervals().to_vec();

            if let Some(attn) = open {
                (
                    ev.clear_reason(attn.ts_ms, now_ms).map(|r| (attn.seq, r)),
                    None,
                    change_ms,
                    blocked,
                )
            } else {
                ev.clear_raised();
                let raise = (eligible(role, task, work)
                    && ev.is_stalled_floored(now_ms, limit_ms, floor_ms))
                .then(|| ev.clone());
                (None, raise, change_ms, blocked)
            }
        };

        self.check_no_progress_alert(
            dir,
            state,
            role,
            work_change_ms,
            &blocked_intervals,
            now_ms,
            floor_ms,
        )?;

        if let Some((target, reason)) = cleared_action {
            record(
                dir,
                EventKind::AttentionCleared {
                    target,
                    reason: Some(reason.into()),
                },
            )?;
            return Ok(());
        }
        if open.is_some() {
            return Ok(());
        }

        if let Some(ev_snap) = raise_snap {
            self.raise_attention(
                Raise {
                    dir,
                    role,
                    reason: STALLED,
                    text: &screen.text,
                    needs_user: false,
                    bound: None,
                    account: None,
                    reset_at_ms: None,
                },
                move |seq| stall_detail(&ev_snap, now_ms, seq, floor_ms),
            )
            .await?;
            if let Some(ev) = self.liveness.borrow_mut().get_mut(&pair) {
                ev.mark_raised(now_ms);
            }
            crate::stagelog::stage_log!("{role} stalled");
        }
        Ok(())
    }

    fn check_looping_alert(
        &self,
        dir: &std::path::Path,
        state: &StudioState,
        role: &str,
        now_ms: u64,
        floor_ms: u64,
    ) -> Result<(), Fail> {
        if let Some(open) = state
            .open_attention()
            .find(|a| a.role == role && a.reason == LOOPING)
        {
            if let Some(reason) = crate::liveness_progress::looping_clear_due(state, open, now_ms) {
                record(
                    dir,
                    EventKind::AttentionCleared {
                        target: open.seq,
                        reason: Some(reason.into()),
                    },
                )?;
            }
            return Ok(());
        }
        if let Some(alert) =
            crate::liveness_progress::evaluate_looping_floored(state, role, now_ms, floor_ms)
        {
            record(
                dir,
                EventKind::AttentionRaised {
                    role: role.into(),
                    reason: LOOPING.into(),
                    detail: crate::liveness_progress::looping_detail(&alert),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            )?;
            crate::stagelog::stage_log!("{role} looping on guard refusals");
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn check_no_progress_alert(
        &self,
        dir: &std::path::Path,
        state: &StudioState,
        role: &str,
        work_change_ms: Option<u64>,
        blocked_intervals: &[(u64, u64)],
        now_ms: u64,
        floor_ms: u64,
    ) -> Result<(), Fail> {
        if let Some(open) = state
            .open_attention()
            .find(|a| a.role == role && a.reason == NO_PROGRESS)
        {
            if let Some(reason) =
                crate::liveness_progress::no_progress_clear_due(state, open, work_change_ms)
            {
                record(
                    dir,
                    EventKind::AttentionCleared {
                        target: open.seq,
                        reason: Some(reason.into()),
                    },
                )?;
            }
            return Ok(());
        }
        if let Some(alert) = crate::liveness_progress::evaluate_no_progress_floored(
            state,
            role,
            work_change_ms,
            blocked_intervals,
            now_ms,
            floor_ms,
        ) {
            record(
                dir,
                EventKind::AttentionRaised {
                    role: role.into(),
                    reason: NO_PROGRESS.into(),
                    detail: crate::liveness_progress::no_progress_detail(&alert),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            )?;
            crate::stagelog::stage_log!("{role} no progress on coding task");
        }
        Ok(())
    }
}

/// Format the `detail` field of `AttentionRaised` (`STALLED`).
pub(crate) fn stall_detail(ev: &Evidence, now_ms: u64, seq: u64, floor_ms: u64) -> String {
    let silent_s = now_ms.saturating_sub(ev.silence_start_ms_floored(floor_ms)) / 1000;
    if let Some((argv, since_ms)) = ev.lock_wait() {
        let dur = age_short(now_ms.saturating_sub(since_ms));
        return format!("waiting on: {argv} for {dur}; screen saved to attention/{seq}.txt");
    }
    if ev.animates_only() {
        return format!(
            "no sign of life for {silent_s}s; screen animates only (spinner); screen saved to attention/{seq}.txt"
        );
    }
    match ev.last_moved_stamp() {
        Some(stamp) => {
            let age = age_short(now_ms.saturating_sub(stamp.at_ms));
            format!(
                "no sign of life for {silent_s}s; last: {} ({}) {age} ago; screen saved to attention/{seq}.txt",
                stamp.desc, stamp.tag
            )
        }
        None => format!("no sign of life for {silent_s}s; screen saved to attention/{seq}.txt"),
    }
}
