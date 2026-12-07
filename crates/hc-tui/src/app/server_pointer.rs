//! Detection and caching of `server-pointer.json` per machine so the client
//! displays `SERVER STOPPED` / `server down [s]` and starts stopped servers
//! with `backlot server start --session <session>` instead of `stage start`.

use std::collections::{BTreeMap, BTreeSet};

use backlot_stage::server_lock::{
    ServerPointer, check_retired_core, parse_pointer, pointer_probe_command,
};
use hc_proto::endpoint::Endpoint;
use hc_proto::exec::ExecParams;
use hc_proto::watch::Link;

use super::App;
use crate::action::Action;

/// Outcome of an asynchronous `machine.exec` probe for `server-pointer.json`.
pub(crate) struct ServerPointerProbe {
    pub(crate) machine: Option<String>,
    pub(crate) core_id: String,
    /// `Some(ptr_opt)` on a conclusive answer (found or absent); `None` on a
    /// transient transport/timeout error so the next publish can retry.
    pub(crate) result: Option<Option<ServerPointer>>,
}

/// Per-machine cache of `server-pointer.json` tombstones.
///
/// `env` starts empty so headless unit tests never read the developer host's
/// `~/.local/state`; the live CLI injects the process environment.
#[derive(Default)]
pub(crate) struct ServerPointers {
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) cache: BTreeMap<Option<String>, (String, Option<ServerPointer>)>,
    pub(crate) manual: BTreeMap<Option<String>, Option<ServerPointer>>,
    pub(crate) in_flight: BTreeSet<(Option<String>, String)>,
    pub(crate) last_running: BTreeMap<Option<String>, bool>,
}

fn pointer_session(ptr: &ServerPointer) -> String {
    let s = ptr.session.trim();
    if s.is_empty() {
        backlot_stage::server_cfg::DEFAULT_SERVER_SESSION.to_owned()
    } else {
        s.to_owned()
    }
}

impl App {
    /// Inject the host process environment for local `server-pointer.json`
    /// lookups (`cli.rs` and filesystem tests).
    pub(crate) fn set_server_env(&mut self, vars: BTreeMap<String, String>) {
        self.server_pointers.env = vars;
        self.server_pointers.cache.remove(&None);
        self.sync_server_pointers();
    }

    /// Override `server-pointer.json` state for `machine` in tests, bypassing
    /// host/RPC probing while keeping the full render and dispatch paths real.
    #[cfg(test)]
    pub(crate) fn set_server_pointer(
        &mut self,
        machine: Option<String>,
        pointer: Option<ServerPointer>,
    ) {
        self.server_pointers.manual.insert(machine, pointer);
        self.sync_server_pointer_views();
    }

    /// Core id reported by the watcher for `machine` (`None` = attached core).
    fn core_id_for(&self, machine: Option<&str>) -> Option<String> {
        match machine {
            None => self.view.core.as_ref().map(|c| c.id.clone()),
            Some(name) => self
                .view
                .machines
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.id.clone()),
        }
    }

    /// `true` when either this core is not a local direct endpoint or the
    /// local `server.lock` is held by `session` (fast-fail on `SIGKILL`).
    pub(super) fn local_server_lock_matches(&self, session: &str) -> bool {
        if !self.local_direct_endpoint() || self.server_pointers.env.is_empty() {
            return true;
        }
        backlot_stage::server_lock::running_server_session_matches(
            &self.server_pointers.env,
            session,
        )
    }

    fn local_direct_endpoint(&self) -> bool {
        !matches!(self.panel_endpoint, Some(Endpoint::Remote(_)))
    }

    /// Server session configured in `server-pointer.json` when `machine` is
    /// server-managed (`None` for plain machines).
    pub(crate) fn server_pointer_session(&self, machine: Option<&str>) -> Option<String> {
        let key = machine.map(str::to_owned);
        if let Some(override_ptr) = self.server_pointers.manual.get(&key) {
            return override_ptr.as_ref().map(pointer_session);
        }
        if let Some((_, ptr)) = self.server_pointers.cache.get(&key) {
            return ptr.as_ref().map(pointer_session);
        }
        if machine.is_none() && self.local_direct_endpoint() && !self.server_pointers.env.is_empty()
        {
            let core_id = self.core_id_for(None);
            return check_retired_core(&self.server_pointers.env, core_id.as_deref())
                .as_ref()
                .map(pointer_session);
        }
        None
    }

    /// `true` when `machine`'s core dir carries `server-pointer.json`.
    pub(crate) fn is_server_managed(&self, machine: Option<&str>) -> bool {
        self.server_pointer_session(machine).is_some()
    }

    /// Set of machines (`None` = local, `Some(name)` = remote) currently known
    /// to carry `server-pointer.json`.
    pub(crate) fn server_managed_set(&self) -> BTreeSet<Option<String>> {
        let mut set = BTreeSet::new();
        for (machine, (_, ptr)) in &self.server_pointers.cache {
            if ptr.is_some() && !self.server_pointers.manual.contains_key(machine) {
                set.insert(machine.clone());
            }
        }
        for (machine, ptr) in &self.server_pointers.manual {
            if ptr.is_some() {
                set.insert(machine.clone());
            }
        }
        if !set.contains(&None)
            && !self.server_pointers.manual.contains_key(&None)
            && self.local_direct_endpoint()
            && !self.server_pointers.env.is_empty()
            && check_retired_core(&self.server_pointers.env, self.core_id_for(None).as_deref())
                .is_some()
        {
            set.insert(None);
        }
        set
    }

    /// Action to start a stopped `machine`: `server start --session <s>` when
    /// server-managed, `None` when stopped central `backlot-cat` has no server
    /// pointer (B2 read-only client), or `stage start` for a plain machine.
    pub(crate) fn start_action_for(&self, machine: Option<String>) -> Option<Action> {
        if let Some(session) = self.server_pointer_session(machine.as_deref()) {
            return Some(crate::studio_cmds::server_start(machine, &session));
        }
        if !self.can_start_stage(machine.as_deref()) {
            return None;
        }
        Some(crate::studio_cmds::stage_start(machine))
    }

    pub(crate) fn sync_server_pointer_views(&mut self) {
        let managed = self.server_managed_set();
        self.panel.server_managed = managed.clone();
        self.hollywood.server_managed = managed;
    }

    /// Probe stopped online machines for `server-pointer.json` and sync
    /// `Panel` / `Hollywood` view sets.
    pub(crate) fn sync_server_pointers(&mut self) {
        if self.plain {
            return;
        }
        let mut targets: Vec<(Option<String>, String, bool)> = Vec::new();
        if let Some(core) = self.view.core.as_ref() {
            targets.push((
                None,
                core.id.clone(),
                matches!(self.view.link, Link::Online),
            ));
        }
        if let Some(machines) = self.view.machines.as_ref() {
            for m in machines {
                targets.push((Some(m.name.clone()), m.id.clone(), m.state == "connected"));
            }
        }

        for (machine, core_id, online) in targets {
            let running = self.machine_stage_running(machine.as_deref());
            let was_running = self
                .server_pointers
                .last_running
                .insert(machine.clone(), running)
                .unwrap_or(false);
            if was_running && !running {
                self.server_pointers.cache.remove(&machine);
            }
            if !online {
                self.server_pointers.cache.remove(&machine);
                continue;
            }
            if running || self.server_pointers.manual.contains_key(&machine) {
                continue;
            }
            let cached_for_core = self
                .server_pointers
                .cache
                .get(&machine)
                .is_some_and(|(id, _)| id == &core_id);
            if cached_for_core {
                continue;
            }
            if machine.is_none() && self.local_direct_endpoint() {
                if !self.server_pointers.env.is_empty() {
                    let ptr = check_retired_core(&self.server_pointers.env, Some(&core_id));
                    self.server_pointers.cache.insert(machine, (core_id, ptr));
                }
                continue;
            }
            if let Some(open) = self.rpc_opener.clone()
                && matches!(self.view.rpc, Link::Online)
                && !core_id.is_empty()
                && tokio::runtime::Handle::try_current().is_ok()
                && self
                    .server_pointers
                    .in_flight
                    .insert((machine.clone(), core_id.clone()))
            {
                let tx = self.sp_tx.clone();
                tokio::spawn(async move {
                    let result = probe_remote_pointer(&open, machine.clone(), &core_id).await;
                    let _ = tx
                        .send(ServerPointerProbe {
                            machine,
                            core_id,
                            result,
                        })
                        .await;
                });
            }
        }
        self.sync_server_pointer_views();
    }

    pub(crate) fn on_sp_reply(&mut self, probe: ServerPointerProbe) {
        self.server_pointers
            .in_flight
            .remove(&(probe.machine.clone(), probe.core_id.clone()));
        let Some(ptr) = probe.result else {
            return;
        };
        self.server_pointers
            .cache
            .insert(probe.machine, (probe.core_id, ptr));
        self.sync_server_pointer_views();
        self.refresh_projection();
        self.sched.mark_dirty(std::time::Instant::now());
    }
}

async fn probe_remote_pointer(
    open: &hc_proto::watch::OpenRpc,
    machine: Option<String>,
    core_id: &str,
) -> Option<Option<ServerPointer>> {
    let client = open().await.ok()?;
    let params = ExecParams {
        on: machine,
        line: Some(pointer_probe_command(core_id)),
        timeout: Some(5.0),
        ..Default::default()
    };
    match client.machine_exec(params).await {
        Ok(r) if !r.timed_out && !r.truncated && r.code == Some(0) => {
            let ptr = r
                .stdout_bytes()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|text| parse_pointer(&text));
            Some(ptr)
        }
        Err(
            hc_proto::client::CallError::Rpc(_) | hc_proto::client::CallError::Unsupported { .. },
        ) => Some(None),
        _ => None,
    }
}
