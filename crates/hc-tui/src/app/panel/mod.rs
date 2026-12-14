//! The studio panel's App wiring: geometry (`chrome_layout`), the
//! `prefix+key` toggle, focused keys, mouse, the action runner and the
//! working-mark animation deadline. The row model and renderer live in
//! `crate::panel`; everything here only feeds them `Panel`, the view's
//! `backlot` document and the inventory's stage flag.

mod actions;
mod enter;
mod grammar;
mod input;
mod keys;
mod layout;
mod mouse;
mod reveal;
mod sections;
mod select;
pub(crate) mod sheet;
mod sheet_nav;

use std::time::Instant;

use hc_proto::endpoint::Endpoint;

use std::sync::Arc;

use super::App;
use crate::machine_versions::Backlot;
use crate::panel::data::MachineSummary;
use crate::panel::{self, PanelConfig, PanelMode, Target};

/// The collapsed strip's fixed width.
pub(crate) const COLLAPSED_WIDTH: u16 = 16;
/// An expanded dock beside the pane must leave this many columns for
/// the pane surface (S2 §1). The collapsed strip's own rule follows
/// from it: 16 + 44 = 60.
pub(crate) const MIN_PANE_BESIDE_DOCK: u16 = 44;
/// The collapsed strip sits beside the panes from this width; under
/// it the strip is a 16-column overlay at the surface's right edge.
pub(crate) const STRIP_BESIDE_COLS: u16 = COLLAPSED_WIDTH + MIN_PANE_BESIDE_DOCK;

impl App {
    // ---------- state ----------

    /// Panel keys/mouse are owned by the panel — focused beside the
    /// panes, or whenever the panel covers the frame: nobody can see
    /// the panes then, so their keys must not reach them either.
    pub(crate) fn panel_focused(&self) -> bool {
        self.panel_mode_at(self.area.0) != PanelMode::Closed
            && (self.panel.focused || self.panel_fullscreen())
    }

    /// Every machine's `backlot` summary for this view — this core's
    /// first, then each added machine's, in `machine.list` order,
    /// backed by the shared cache so callers never deep-clone the full
    /// summary tree.
    pub(crate) fn panel_summaries(&self) -> Arc<Vec<MachineSummary>> {
        self.panel_summaries_shared()
    }

    /// Shared parsed summaries for hot paths. Deserializing every
    /// machine's large studio document once per frame dominated the
    /// realistic studio scene; the published view fingerprint already
    /// changes exactly when any of those documents is republished.
    pub(crate) fn panel_summaries_shared(&self) -> Arc<Vec<MachineSummary>> {
        if let Some((cached_key, summaries)) = self.panel_summaries_cache.borrow().as_ref()
            && cached_key.matches(self)
        {
            return Arc::clone(summaries);
        }
        let key = super::composition_inputs::SummaryDocInputs::capture(self);
        let summaries = Arc::new(panel::data::summaries(&self.view));
        *self.panel_summaries_cache.borrow_mut() = Some((key, Arc::clone(&summaries)));
        summaries
    }
    /// Whether the `›` line owns the keys — `Compose`: the panel is
    /// focused, the selection sits on a `Input` row and the explicit
    /// `panel.editing` latch is set (R3-B2). `Resting` on the same
    /// row keeps `j`/`k`/`m`/`Esc` navigation live.
    pub(crate) fn panel_editing(&self) -> bool {
        self.panel.focused
            && self.panel.editing
            && matches!(self.panel.selected, Some(Target::Input(_)))
    }

    /// Wall-clock time (Unix epoch ms) used for `backlot-lease` checks.
    pub(super) fn lease_now_ms(&self) -> u64 {
        #[cfg(test)]
        if let Some(ms) = self.lease_clock_override_ms {
            return ms;
        }
        if let Some((base_wall_ms, base_instant)) = self.lease_clock_base {
            let elapsed = self
                .now()
                .saturating_duration_since(base_instant)
                .as_millis()
                .min(u128::from(u64::MAX)) as u64;
            return base_wall_ms.saturating_add(elapsed);
        }
        crate::update_state::now_ms()
    }

    /// Whether `machine`'s (`None` is this core) stage or server is live:
    /// either a live `backlot-stage`/`backlot-server` terminal or a valid
    /// `backlot-lease` (plus local `server.lock` session match on local cores).
    pub(super) fn machine_stage_running(&self, machine: Option<&str>) -> bool {
        if panel::data::stage_terminal_live(&self.view, machine) {
            return true;
        }
        let Some(lease) = panel::data::valid_lease_at(&self.view, machine, self.lease_now_ms())
        else {
            return false;
        };
        machine.is_some() || self.local_server_lock_matches(&lease.session)
    }

    pub(super) fn machine_server_stopped(&self, machine: Option<&str>) -> bool {
        panel::data::has_catalog_doc(&self.view, machine) && !self.machine_stage_running(machine)
    }

    pub(super) fn hollywood_status(
        &self,
    ) -> impl Fn(Option<&str>) -> (crate::hollywood::Conn, bool) + '_ {
        move |machine| {
            (
                crate::hollywood::conn_of(&self.view, machine),
                self.machine_stage_running(machine),
            )
        }
    }

    #[cfg(test)]
    pub(crate) fn set_lease_clock_base(&mut self, wall_ms: u64) {
        self.lease_clock_override_ms = None;
        self.lease_clock_base = Some((wall_ms, self.now()));
        self.sync_lease_expiry_deadline();
    }

    #[cfg(test)]
    pub(crate) fn set_lease_now_ms(&mut self, now_ms: u64) {
        self.lease_clock_override_ms = Some(now_ms);
        self.sync_lease_expiry_deadline();
    }

    /// Recompute the one-shot wake deadline for any machine whose liveness
    /// currently depends solely on `backlot-lease` (no live stage terminal).
    pub(super) fn sync_lease_expiry_deadline(&mut self) {
        let now = self.now();
        let now_ms = self.lease_now_ms();
        let mut earliest: Option<std::time::Instant> = None;
        for key in self.view.documents.keys() {
            if key.name != backlot_model::lease_wire::LEASE_DOC_NAME {
                continue;
            }
            let machine = key.machine.as_deref();
            if panel::data::stage_terminal_live(&self.view, machine) {
                continue;
            }
            let Some(lease) = panel::data::valid_lease_at(&self.view, machine, now_ms) else {
                continue;
            };
            if machine.is_none() && !self.local_server_lock_matches(&lease.session) {
                continue;
            }
            // Add a 50 ms margin past `renewed_ms + ttl_ms` so clock rounding
            // never wakes slightly early while the lease is still accepted.
            let expire_at_ms = lease.expires_at_ms().saturating_add(50);
            let wait_ms = expire_at_ms.saturating_sub(now_ms);
            let deadline = now + std::time::Duration::from_millis(wait_ms);
            earliest = Some(earliest.map_or(deadline, |cur| cur.min(deadline)));
        }
        self.lease_expiry_deadline = earliest;
    }

    /// Re-evaluate views/pointers once a `backlot-lease` expiry deadline passes
    /// so an idle server client redraws without core document traffic.
    pub(super) fn tick_lease_expiry(&mut self, now: std::time::Instant) -> bool {
        let Some(deadline) = self.lease_expiry_deadline else {
            return false;
        };
        if now < deadline {
            return false;
        }
        self.lease_expiry_deadline = None;
        self.sync_server_pointers();
        self.sync_studio();
        self.sync_studio_index();
        self.sync_lease_expiry_deadline();
        self.sched.mark_dirty(now);
        true
    }

    /// Whether `machine` is connected — `None` (this core) always
    /// is; an unlisted machine that still published a document reads
    /// as up so its block does not lie about reachability.
    pub(crate) fn machine_reachable(&self, machine: Option<&str>) -> bool {
        match machine {
            None => true,
            Some(name) => self
                .view
                .machines
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.state == "connected")
                .unwrap_or(true),
        }
    }

    /// S2: the newest install that outranks this client — the local
    /// stage's published `backlot_version` (and build id) or an
    /// installed `backlot --version` the six-hour probe answered.
    /// `None` while nothing is newer, so the lot says nothing.
    pub(crate) fn update_hint(&self) -> Option<crate::panel::UpdateHint> {
        let mut candidates = Vec::new();
        let summaries = self.panel_summaries();
        if let Some(local) = summaries.iter().find(|summary| summary.machine.is_none())
            && let Some(version) = &local.summary.backlot_version
        {
            candidates.push((version.clone(), local.summary.backlot_build.clone()));
        }
        for machine in self.view.machines.as_deref().unwrap_or_default() {
            if let Backlot::Installed { version, .. } =
                self.machine_versions.state(&machine.name, None)
            {
                candidates.push((version, None));
            }
        }
        crate::panel::newest(
            env!("CARGO_PKG_VERSION"),
            option_env!("BACKLOT_BUILD_ID"),
            &candidates,
        )
    }

    /// The toggle chord (`prefix+<panel.key>`): closed or auto-hidden
    /// opens expanded and focused; visible-but-unfocused focuses;
    /// focused (or overlay) closes. Opening or focusing selects the
    /// first actionable row — a row cursor is always visible while the
    /// panel owns the keys (A2.2).
    pub(crate) fn panel_toggle(&mut self) {
        if self.panel_mode_at(self.area.0) == PanelMode::Closed {
            self.panel.mode = PanelMode::Expanded;
            self.panel.focused = true;
            self.panel_select_first();
            self.set_workspace_focus(crate::focus::WorkspaceRegion::Lot(self.derived_lot_level()));
            return;
        }
        // Full-screen owns the keys: the chord closes on the first
        // press, even when the focus latch is off after a resize from
        // beside to full-screen.
        if self.panel_fullscreen() || self.panel_focused() {
            self.panel_close();
            return;
        }
        self.panel.focused = true;
        if self.panel.selected.is_none() {
            self.panel_select_first();
        }
        self.set_workspace_focus(crate::focus::WorkspaceRegion::Lot(self.derived_lot_level()));
    }

    /// Whether `key` is the configured `focus_lot` binding (`alt+l`
    /// by default): active in studio mode (`!plain`), disabled inside
    /// a running dock/CallSheet compose or inline finish confirm.
    pub(crate) fn focus_lot_press(&self, key: &super::input::TerminalKey) -> bool {
        if !self.studio.active
            || self.panel_editing()
            || self.hollywood.editing
            || self.panel.finish_confirm.is_some()
        {
            return false;
        }
        let matched = crate::input::terminal_key_of(key);
        self.panel_config.keys.focus_lot_matches(&matched)
    }

    /// Show and focus the lot according to §1.2.4:
    /// - From `Terminal`/`Tree`/`Cast`/`CallSheet`: open Lot and enter the
    ///   target studio on its priority landing row (or `Studios` if none).
    /// - From `Lot(Studios)`: enter the selected studio (or activate
    ///   `+ new` / `setup`).
    /// - 2nd press from `Lot(InsideStudio(S))` / `RowActions`: jump into
    ///   `Compose` on `S`.
    pub(crate) fn focus_lot(&mut self) {
        use crate::focus::{LotLevel, TellTarget, WorkspaceRegion};
        if !self.focus.modals.is_empty()
            || self.panel_editing()
            || self.hollywood.editing
            || self.panel.finish_confirm.is_some()
        {
            return;
        }
        self.panel.mode = PanelMode::Expanded;
        match self.focus.workspace.clone() {
            WorkspaceRegion::Lot(LotLevel::InsideStudio(studio))
            | WorkspaceRegion::Lot(LotLevel::RowActions { studio, .. }) => {
                self.enter_lot_compose(&studio, TellTarget::default());
            }
            WorkspaceRegion::Lot(LotLevel::Compose { .. }) => {}
            WorkspaceRegion::Lot(LotLevel::Studios) => {
                let target = self
                    .panel
                    .selected
                    .clone()
                    .or_else(|| self.default_studios_target());
                match target {
                    Some(crate::panel::Target::Setup | crate::panel::Target::Stage(_)) => {
                        self.panel_activate_target(target);
                    }
                    Some(other) => {
                        if let Some(key) = other
                            .studio()
                            .cloned()
                            .or_else(|| self.studio.current.clone())
                        {
                            self.enter_studio_in_lot(&key);
                        } else {
                            self.enter_studios_level();
                        }
                    }
                    None => self.enter_studios_level(),
                }
            }
            WorkspaceRegion::CallSheet(_) => {
                let studio = self
                    .hollywood
                    .selected
                    .as_ref()
                    .and_then(|t| t.studio().cloned())
                    .or_else(|| self.studio.current.clone());
                self.call_sheet_return = None;
                self.hollywood_collapse();
                if let Some(key) = studio {
                    self.enter_studio_in_lot(&key);
                } else {
                    self.enter_studios_level();
                }
            }
            WorkspaceRegion::Tree => {
                let tree_studio = match self.tree_focus.clone() {
                    Some(crate::chrome::studio_tree::SidebarRow::Workspace {
                        endpoint,
                        workspace_id,
                    }) => self.studio_for_workspace(&endpoint, &workspace_id),
                    Some(crate::chrome::studio_tree::SidebarRow::Studio {
                        endpoint,
                        row:
                            crate::chrome::studio_tree::Row::Studio { id, .. }
                            | crate::chrome::studio_tree::Row::Finished { id },
                    }) => Some(crate::studio::StudioKey {
                        machine: match endpoint {
                            crate::chrome::snapshot::ClientEndpointId::Local => None,
                            crate::chrome::snapshot::ClientEndpointId::Remote(m) => Some(m),
                        },
                        id,
                    }),
                    _ => None,
                };
                if let Some(key) = tree_studio.or_else(|| self.studio.current.clone()) {
                    self.enter_studio_in_lot(&key);
                } else {
                    self.enter_studios_level();
                }
            }
            WorkspaceRegion::Cast => {
                if let Some(key) = self
                    .cast_studio_key()
                    .or_else(|| self.studio.current.clone())
                {
                    self.enter_studio_in_lot(&key);
                } else {
                    self.enter_studios_level();
                }
            }
            WorkspaceRegion::Terminal => {
                if let Some(key) = self.studio.current.clone() {
                    self.enter_studio_in_lot(&key);
                } else {
                    self.enter_studios_level();
                }
            }
        }
    }

    /// Close the panel and drop every piece of interaction state.
    pub(super) fn panel_close(&mut self) {
        self.panel.mode = PanelMode::Closed;
        self.panel.focused = false;
        self.panel.editing = false;
        self.panel.reset_history_nav();
        self.panel.selected = None;
        self.panel.selected_row = None;
        self.panel.drawer = None;
        self.panel_anim_deadline = None;
        if matches!(self.focus.workspace, crate::focus::WorkspaceRegion::Lot(_)) {
            self.set_workspace_focus(crate::focus::WorkspaceRegion::Terminal);
        }
    }

    /// Leave the panel after a row focused a terminal: full-screen
    /// closes (the pane becomes visible), beside stays open unfocused.
    pub(super) fn panel_leave(&mut self) {
        self.panel.editing = false;
        self.panel.reset_history_nav();
        if self.panel_fullscreen() {
            self.panel_close();
        } else {
            self.panel.focused = false;
            if matches!(self.focus.workspace, crate::focus::WorkspaceRegion::Lot(_)) {
                self.set_workspace_focus(crate::focus::WorkspaceRegion::Terminal);
            }
        }
    }

    /// A press the focused pane refused while the dock sits drawn
    /// beside the panes, unfocused: the press stays refused — it is
    /// never re-read as a dock action — but the dock takes the keys
    /// from here on. One-way: a pane that comes back never takes the
    /// keys back by itself; the dock keeps them until `Esc`, whose
    /// fate `panel_esc_closes` computes from the pane's state right
    /// then. The hand-off also selects the first actionable row, so
    /// the footer's `m`/`⏎` promise holds on a dock never toggled,
    /// and the notice says where the keys went.
    pub(super) fn dead_pane_handoff(&mut self) {
        if self.panel_mode_at(self.area.0) == PanelMode::Closed
            || self.panel_fullscreen()
            || self.panel.focused
            || !self.pane.input_refused()
        {
            return;
        }
        self.panel.focused = true;
        // A dock never toggled has no row cursor — the same
        // first-row selection `panel_toggle` does when it first
        // shows the dock.
        if self.panel.selected.is_none() {
            self.panel_select_first();
        }
        // The dock hand-off says it better than the pane's generic
        // text — take the rejection so the wake does not re-show it.
        self.pane.take_input_rejection();
        self.show_notice("Pane exited", "keys go to the dock");
    }

    /// Collapsed ↔ expanded (the `c` key and the title click).
    pub(super) fn panel_flip_mode(&mut self) {
        self.panel.mode = match self.panel.mode {
            PanelMode::Collapsed => PanelMode::Expanded,
            _ => PanelMode::Collapsed,
        };
    }

    // ---------- animation ----------

    /// Whether any spinner animation deadline is currently armed.
    #[cfg(test)]
    pub(crate) fn has_animation(&self) -> bool {
        self.panel_anim_deadline.is_some() || self.opening_anim_deadline.is_some()
    }

    /// The one-shot spin deadline fired: advance the frame, redraw —
    /// the draw re-arms the deadline only while a working mark is
    /// still on screen.
    pub(crate) fn tick_panel(&mut self, now: Instant) {
        if self.panel_anim_deadline.is_some_and(|due| due <= now) {
            self.panel_anim_deadline = None;
            self.panel.spin = self.panel.spin.wrapping_add(1);
            self.sched.mark_animation_dirty(now);
        }
    }

    // ---------- wiring ----------

    /// cli injects the resolved `[panel]` config and, when the file
    /// was malformed or carried an invalid key, its notice.
    pub(crate) fn set_panel_config(
        &mut self,
        config: PanelConfig,
        notice: Option<String>,
        path: &std::path::Path,
    ) {
        // `load` already falls back to `y` on a bad key — guard any
        // other caller the same way so the chord can never die.
        self.panel_key_combo = crate::config::parse_key_combo(&config.key)
            .or_else(|| crate::config::parse_key_combo("y"));
        self.panel_config = config;
        self.panel_config_path = path.to_path_buf();
        if let Some(notice) = notice {
            self.show_notice("Panel config", &notice);
        }
    }

    /// cli injects the endpoint's action flags so spawned `backlot`
    /// commands reach the same core's ledger.
    pub(crate) fn set_panel_endpoint(&mut self, endpoint: &Endpoint) {
        self.panel_endpoint = Some(endpoint.clone());
        self.panel_endpoint_args = match endpoint {
            Endpoint::Local(local) => vec!["--session".into(), local.session.clone()],
            Endpoint::Remote(remote) => vec![
                "--remote".into(),
                remote.target.clone(),
                "--session".into(),
                remote.session.clone(),
            ],
        };
    }

    /// cli sets the named `--server` target when connected to a central server.
    pub(crate) fn set_server_target(
        &mut self,
        target: Option<backlot_stage::server_cfg::ServerTarget>,
    ) {
        self.server_target = target;
    }

    /// `true` when reading/acting against a central server (`--server`,
    /// `BACKLOT_SERVER`, `[client]`, or `backlot-cat` published on the core).
    pub(crate) fn server_mode(&self) -> bool {
        self.server_target.is_some() || panel::data::has_catalog_doc(&self.view, None)
    }

    /// `false` in non-server-pointer `--server` mode or when `backlot-cat`
    /// exists on `machine`: client TUI never starts an unknown server itself.
    /// Server-managed machines carrying `server-pointer.json` are started
    /// with `backlot server start --session <session>`.
    pub(crate) fn can_start_stage(&self, machine: Option<&str>) -> bool {
        if self.is_server_managed(machine) {
            return true;
        }
        !(self.server_target.is_some() && machine.is_none())
            && !panel::data::has_catalog_doc(&self.view, machine)
    }

    /// One-line start command when `backlot-cat` exists while the server
    /// terminal is gone and no `server-pointer.json` grants direct `s` start.
    pub(crate) fn server_stopped_command(&self, max_width: Option<usize>) -> Option<String> {
        if self.is_server_managed(None) || !self.machine_server_stopped(None) {
            return None;
        }
        let ep_session = match self.panel_endpoint.as_ref() {
            Some(Endpoint::Remote(r)) => Some(r.session.as_str()),
            Some(Endpoint::Local(l)) => Some(l.session.as_str()),
            None => None,
        };
        let session = self
            .server_target
            .as_ref()
            .map(|t| t.session.as_str())
            .or(ep_session);
        Some(panel::data::stopped_server_line(session, max_width))
    }

    /// cli installs the shared-RPC runner once the client is up.
    pub(crate) fn set_remote_runner(&mut self, runner: panel::RemoteRunner) {
        self.remote_runner = Some(runner);
    }
}
