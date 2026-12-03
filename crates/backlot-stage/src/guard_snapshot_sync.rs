//! Policy snapshot sync (`guard.json`) and machine PATH probing (B4 slice 7).
//!
//! Writes one minimal [`GuardSnapshot`] JSON file to `<machine base>/guard.json`
//! via `file.write{on}` at role launch and whenever any guard input changes,
//! and reads the machine's own `PATH` / `[runner_env.<runner>]` without leaking
//! the hub's `exe_dir` or `PATH`.

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::guard_snapshot::GuardSnapshot;
use hc_proto::exec::ExecParams;
use hc_proto::file::{FileReadParams, FileWriteParams};

use crate::daemon::Stage;
use crate::store;

/// Relative filename of the policy snapshot inside `<machine base>`.
pub(crate) const SNAPSHOT_FILE: &str = "guard.json";

/// Shell probe run via `machine.exec{on}` to fetch the machine's `$PATH`,
/// optional user `[runner_env]` config path, and `$HOME` for launch-time
/// toolchain preparation. Older probes may omit the third line; callers treat
/// it as unknown rather than guessing with the hub's home.
pub(crate) fn machine_path_probe_sh() -> &'static str {
    r#"printf "%s\n%s\n%s" "$PATH" "${XDG_CONFIG_HOME:-$HOME/.config}/backlot/config.toml" "$HOME""#
}

/// Full path of `<machine base>/guard.json`.
pub(crate) fn snapshot_path(worker_dir: &str) -> String {
    format!("{}/{SNAPSHOT_FILE}", worker_dir.trim_end_matches('/'))
}

impl Stage {
    /// Sync `<worker_dir>/guard.json` to `machine` when `force` is true or
    /// when any policy input differs from the last snapshot written in this
    /// stage run.
    #[cfg(test)]
    pub(crate) async fn sync_guard_snapshot(&self, studio: &str, dir: &Path, force: bool) {
        self.sync_guard_snapshot_at(studio, dir, force, crate::live::now_ms())
            .await;
    }

    pub(crate) async fn sync_guard_snapshot_at(
        &self,
        studio: &str,
        dir: &Path,
        force: bool,
        now_ms: u64,
    ) {
        let Ok(state) = store::load_state(dir) else {
            return;
        };
        let Some(cfg) = state.studio.as_ref() else {
            return;
        };
        let (Some(machine), Some(worker_dir)) = (cfg.machine.as_deref(), cfg.worker_dir.as_deref())
        else {
            return;
        };
        if self.is_machine_down(Some(machine)) {
            return;
        }
        let Some(snap) = GuardSnapshot::from_state(studio, &state) else {
            return;
        };
        if !force
            && self
                .guard_snapshots
                .borrow()
                .get(studio)
                .is_some_and(|prev| snap.inputs_eq(prev))
        {
            return;
        }
        let Ok(mut body) = serde_json::to_vec_pretty(&snap) else {
            return;
        };
        body.push(b'\n');
        let path = snapshot_path(worker_dir);
        let params = FileWriteParams::new(Some(machine.to_string()), path, &body);
        let res = self.client.file_write(params).await;
        self.observe_machine_call(Some(machine), &res, now_ms);
        match res {
            Ok(_) => {
                self.guard_snapshots
                    .borrow_mut()
                    .insert(studio.to_string(), snap);
            }
            Err(e) if crate::driver::is_line_down_call_error(&e) => {}
            Err(e) => {
                self.log_role_doc_error(
                    studio,
                    &crate::cli::Fail::refused(format!("guard snapshot write: {e}")),
                );
            }
        }
    }

    /// Probe the machine's own `PATH` and optional `[runner_env.<runner>]`
    /// table on that machine, never inheriting the hub's `exe_dir` or `PATH`.
    pub(crate) async fn machine_launch_env(
        &self,
        machine: &str,
        runner: &str,
        now_ms: u64,
    ) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let res = self
            .client
            .machine_exec(ExecParams {
                on: Some(machine.to_string()),
                line: Some(machine_path_probe_sh().to_string()),
                timeout: Some(crate::remote_git::git_timeout_secs()),
                ..Default::default()
            })
            .await;
        self.observe_machine_call(Some(machine), &res, now_ms);
        let Ok(res) = res else {
            return out;
        };
        if res.code != Some(0) || res.timed_out {
            return out;
        }
        let Some(text) = res.stdout_text() else {
            return out;
        };
        let mut lines = text.lines();
        let machine_path = lines.next().unwrap_or("").trim().to_string();
        let cfg_path = lines.next().unwrap_or("").trim().to_string();
        let machine_home = lines.next().unwrap_or("").trim().to_string();
        if !machine_path.is_empty() {
            out.insert("PATH".to_string(), machine_path);
        }
        if !machine_home.is_empty() {
            out.insert("HOME".to_string(), machine_home);
        }
        if !cfg_path.is_empty()
            && let Ok(file) = self
                .client
                .file_read(FileReadParams {
                    on: Some(machine.to_string()),
                    path: cfg_path,
                    ..Default::default()
                })
                .await
            && !file.text.trim().is_empty()
            && let Ok(cfg_env) = crate::config::runner_env_in(&file.text, runner)
        {
            out.extend(cfg_env);
        }
        out
    }
}
