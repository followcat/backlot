//! Close/exit observational usage capture (AD-82).
//!
//! A one-shot `audit` or `supervisor` role is often closed right after its
//! `backlot verdict` / `backlot tell` tool call, before a final `Stop` hook
//! reaches disk. The polling capture in `sample.rs` then never sees the turn
//! end and `backlot metrics` reports the role as missing. This module flushes
//! the role's current turn once more on every local exit path. It is
//! counts-only, best-effort and never part of the ledger.

use std::path::Path;

use backlot_model::state::{RoleLifecycle, StudioState};

use crate::daemon::Stage;
use crate::reconcile::LiveTerminal;
use crate::signals;
use crate::usage_readers;

impl Stage {
    /// Record the working directories of this studio's live role terminals —
    /// the `devin`, `cmd` and `claude` readers need `cwd` and the close path
    /// has no [`crate::reconcile::Action`] field for it. Called from
    /// `studio_pass` beside `reconcile::studio_view` so a close later in the
    /// same tick still finds the terminal's directory.
    pub(crate) fn record_role_cwd(&self, studio: &str, state: &StudioState, live: &[LiveTerminal]) {
        let mut cwds = self.role_cwd.borrow_mut();
        for role in state.roles.keys() {
            let Some(name) = crate::reconcile::terminal_name(studio, role) else {
                continue;
            };
            let Some(term) = live.iter().find(|t| {
                t.name == name
                    && t.labels.get("backlot.studio").is_some_and(|s| s == studio)
                    && !t.labels.contains_key("backlot.shell")
            }) else {
                continue;
            };
            cwds.insert((studio.to_string(), role.clone()), term.cwd.clone());
        }
    }

    /// Flush `role`'s current turn into `roles/<role>/usage.jsonl`.
    ///
    /// Hub/local studios only: a machine role's runner files live on the
    /// worker. Returns `true` once the turn is settled on disk (written, or
    /// already there) and `false` when there is nothing readable yet, so the
    /// caller may retry. Never returns an error, never touches the ledger and
    /// never blocks a close.
    ///
    /// Idempotency is runner-specific. `agy` delegates to
    /// [`usage_readers::append_turn_usage`], whose reader-supplied
    /// `turn_ts_ms` dedupes or atomically upgrades the same turn. The other
    /// readers leave `turn_ts_ms` empty, so this anchors their turn to the
    /// `Stop` signal, a turn-start signal, or the role's start instead: a
    /// blind `now_ms` would double-count a turn polling already captured.
    pub(crate) fn flush_role_usage(
        &self,
        studio: &str,
        dir: &Path,
        state: &StudioState,
        role: &str,
        now_ms: u64,
    ) -> bool {
        if state
            .studio
            .as_ref()
            .and_then(|s| s.machine.as_deref())
            .is_some()
        {
            return false;
        }
        let Some(entry) = state.roles.get(role) else {
            return false;
        };
        let Some(actor) = entry.actor.as_ref() else {
            return false;
        };
        if matches!(actor.runner.as_str(), "pi" | "omp") {
            let Some(session) = entry.session_id.as_deref() else {
                return false;
            };
            return crate::usage_pi::sync_session_usage(
                dir,
                role,
                &actor.runner,
                session,
                actor.model.as_str(),
            );
        }
        let Some(home) = self.env_vars.get("HOME").map(Path::new) else {
            return false;
        };
        let pair = (studio.to_string(), role.to_string());
        let tail = signals::tail(&signals::signals_path(dir, role));
        let session = match entry.session_id.as_deref() {
            Some(session) => session.to_string(),
            None => {
                // An ultra-short `PostLaunch` role can close before the watch
                // recorded its `RoleSession`. Only agy transcripts are safe to
                // attribute this way, and only to a signal written after this
                // role's life began (`v8-3` cross-consult bleed).
                if actor.runner != "agy" || entry.lifecycle() != RoleLifecycle::Live {
                    return false;
                }
                let Some(session) = signals::newest_session_id(&tail, entry.since_ms) else {
                    return false;
                };
                session
            }
        };
        let sig = signals::last_non_notification(&tail, &session);
        let cwd = self
            .role_cwd
            .borrow()
            .get(&pair)
            .filter(|s| !s.is_empty())
            .cloned()
            .or_else(|| {
                sig.as_ref()
                    .and_then(|s| s.cwd.clone())
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                state.studio.as_ref().map(|cfg| {
                    crate::workareas::role_dir(dir, &cfg.repo, role, cfg.no_git)
                        .to_string_lossy()
                        .into_owned()
                })
            })
            .unwrap_or_default();
        let model = actor.model.as_str();
        if actor.runner == "agy" {
            return usage_readers::append_turn_usage(
                dir,
                role,
                &actor.runner,
                home,
                &cwd,
                &session,
                model,
                now_ms,
            );
        }
        let path = usage_readers::usage_path(dir, role);
        let Some(sig) = sig else {
            // No signal at all for this session: a hookless or lost role.
            // When the transcript carries its own turn timestamp (`turn_ts_ms`),
            // `append_turn_usage` is already turn-stable and idempotent across
            // idle resumes and subsequent turns (matching `agy`).
            let cur = usage_readers::read_turn_usage(&actor.runner, home, &cwd, &session, model);
            if let Some(ref cur) = cur {
                if cur.turn_ts_ms.is_some() {
                    return usage_readers::append_turn_usage(
                        dir,
                        role,
                        &actor.runner,
                        home,
                        &cwd,
                        &session,
                        model,
                        now_ms,
                    );
                }
            } else {
                return false;
            }
            // Timestamp-less transcript: live roles anchor to their start (a
            // stage restart must not re-count a turn captured before it); a
            // finished role skips any record already flushed for this session.
            let cutoff = match entry.lifecycle() {
                RoleLifecycle::Live => Some(entry.since_ms),
                RoleLifecycle::Lost | RoleLifecycle::Closed => None,
            };
            if usage_readers::has_record_since(&path, &session, cutoff) {
                return true;
            }
            // Idle resume guard (M-15): on a timestamp-less transcript, if this
            // session already flushed a turn before `entry.since_ms` with
            // identical counts, do not double-count it on a second close.
            if entry.lifecycle() == RoleLifecycle::Live
                && let Some(prev) = usage_readers::stream_usage_file(&path, None)
                    .and_then(|rows| rows.into_iter().rev().find(|r| r.session == session))
                && let Some(cur) = cur
            {
                let cur_model = cur.model.as_deref().unwrap_or(model);
                if prev.model == cur_model
                    && prev.input_tokens == cur.input_tokens
                    && prev.output_tokens == cur.output_tokens
                    && prev.cache_read_tokens == cur.cache_read_tokens
                    && prev.cache_write_tokens == cur.cache_write_tokens
                    && prev.llm_calls == cur.llm_calls
                {
                    return true;
                }
            }
            return usage_readers::append_turn_usage(
                dir,
                role,
                &actor.runner,
                home,
                &cwd,
                &session,
                model,
                now_ms,
            );
        };
        if matches!(sig.event.as_str(), "Stop" | "StopFailure") {
            if self.usage_stop.borrow().get(&pair).copied() == Some(sig.ts_ms) {
                return true;
            }
            let settled = usage_readers::append_turn_usage(
                dir,
                role,
                &actor.runner,
                home,
                &cwd,
                &session,
                model,
                sig.ts_ms,
            );
            if settled {
                self.usage_stop.borrow_mut().insert(pair, sig.ts_ms);
            }
            return settled;
        }
        // A mid-turn signal (a frozen or interrupted turn): anchor the turn
        // at its newest prompt so every retry maps to the same record.
        let prompt = signals::last_prompt_submit(&tail, &session);
        let turn_start = prompt.as_ref().map_or(sig.ts_ms, |p| p.ts_ms);
        if usage_readers::has_record_since(&path, &session, Some(turn_start)) {
            return true;
        }
        if actor.runner == "devin"
            && let Some(prompt) = prompt
        {
            // When `devin` is closed mid-turn on a multi-turn session, its
            // `transcripts/<session>.json` may still reflect the previous turn.
            // Require a turn timestamp at or after the current prompt so stale
            // JSON falls back to `sessions.db`.
            let min_ts = Some(prompt.ts_ms.saturating_sub(2_000));
            let Some(usage) =
                crate::usage_runner_readers::read_devin_since(home, &session, min_ts, model)
            else {
                return false;
            };
            let record = usage_readers::UsageRecord {
                ts_ms: usage.turn_ts_ms.unwrap_or(sig.ts_ms),
                session,
                model: usage.model.unwrap_or_else(|| model.to_string()),
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_read_tokens: usage.cache_read_tokens,
                cache_write_tokens: usage.cache_write_tokens,
                llm_calls: usage.llm_calls,
            };
            return usage_readers::write_record(&path, record);
        }
        usage_readers::append_turn_usage(
            dir,
            role,
            &actor.runner,
            home,
            &cwd,
            &session,
            model,
            sig.ts_ms,
        )
    }
}
