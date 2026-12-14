//! Input fingerprints for the studio-chrome composition caches. The
//! hashes deliberately read the values the renderers read — the published
//! view plus panel/Hollywood UI state — rather than the scheduler's
//! global dirty revision, so pane output and pane-only keys do not
//! invalidate unchanged chrome.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::App;

fn hasher() -> std::collections::hash_map::DefaultHasher {
    std::collections::hash_map::DefaultHasher::new()
}

fn hash_debug<T: std::fmt::Debug>(state: &mut impl Hasher, value: &T) {
    format!("{value:?}").hash(state);
}

fn finish(state: std::collections::hash_map::DefaultHasher) -> u64 {
    state.finish()
}

fn hash_editor(state: &mut impl Hasher, editor: &crate::chrome::text_editor::TextEditor) {
    hash_debug(state, editor);
}

/// Owning key covering only inputs read by `panel::data::summaries`:
/// generation, ordered machine names, and owning `Arc<Document>` clones plus
/// `(version, fetching, error)` for every `backlot` summary document. Holding
/// the `Arc<Document>` clones prevents allocator ABA reuse from colliding after
/// an old document is dropped and replaced at the same `version`.
pub(super) struct SummaryDocInputs {
    generation: u64,
    machine_names: Vec<String>,
    docs: Vec<(
        hc_proto::watch::DocKey,
        Arc<hc_proto::watch::Document>,
        u64,
        bool,
        Option<String>,
    )>,
}

impl SummaryDocInputs {
    pub(super) fn matches(&self, app: &App) -> bool {
        if self.generation != app.view.generation {
            return false;
        }
        let names = app.view.machines.iter().flatten().map(|m| m.name.as_str());
        if !self.machine_names.iter().map(String::as_str).eq(names) {
            return false;
        }
        let mut docs = app
            .view
            .documents
            .iter()
            .filter(|(k, _)| k.name == crate::panel::data::DOCUMENT);
        for (key, doc, version, fetching, error) in &self.docs {
            let Some((cur_key, cur_doc)) = docs.next() else {
                return false;
            };
            if key != cur_key
                || !Arc::ptr_eq(doc, cur_doc)
                || *version != cur_doc.version
                || *fetching != cur_doc.fetching
                || error != &cur_doc.error
            {
                return false;
            }
        }
        docs.next().is_none()
    }

    pub(super) fn capture(app: &App) -> Self {
        let machine_names = app
            .view
            .machines
            .iter()
            .flatten()
            .map(|m| m.name.clone())
            .collect();
        let docs = app
            .view
            .documents
            .iter()
            .filter(|(k, _)| k.name == crate::panel::data::DOCUMENT)
            .map(|(k, d)| {
                (
                    k.clone(),
                    Arc::clone(d),
                    d.version,
                    d.fetching,
                    d.error.clone(),
                )
            })
            .collect();
        Self {
            generation: app.view.generation,
            machine_names,
            docs,
        }
    }
}

/// The published watcher state both chrome renderers read. Document
/// values are immutable behind `Arc`; pointer identity plus the core's
/// document version identifies them without serializing large summaries
/// every frame.
pub(super) fn view_inputs(app: &App) -> u64 {
    let mut h = hasher();
    app.view.version.hash(&mut h);
    app.view.generation.hash(&mut h);
    hash_debug(&mut h, &app.view.link);
    hash_debug(&mut h, &app.view.rpc);
    hash_debug(&mut h, &app.view.core);
    app.view.features.hash(&mut h);
    (Arc::as_ptr(&app.view.inventory) as usize).hash(&mut h);
    hash_debug(&mut h, &app.view.activity_receipts);
    hash_debug(&mut h, &app.view.machines);
    (Arc::as_ptr(&app.view.documents) as usize).hash(&mut h);
    for (key, document) in app.view.documents.iter() {
        hash_debug(&mut h, key);
        (Arc::as_ptr(document) as usize).hash(&mut h);
        document.version.hash(&mut h);
        document.fetching.hash(&mut h);
        document.error.hash(&mut h);
    }
    app.view.notes.hash(&mut h);
    hash_stage_liveness(app, &mut h);
    finish(h)
}

fn hash_stage_liveness(app: &App, state: &mut impl Hasher) {
    app.machine_stage_running(None).hash(state);
    for machine in app.view.machines.iter().flatten() {
        machine.name.hash(state);
        app.machine_stage_running(Some(machine.name.as_str()))
            .hash(state);
    }
    for key in app.view.documents.keys() {
        if key.name == backlot_model::lease_wire::LEASE_DOC_NAME
            && let Some(machine) = key.machine.as_deref()
        {
            machine.hash(state);
            app.machine_stage_running(Some(machine)).hash(state);
        }
    }
}

fn hash_panel_state(app: &App, state: &mut impl Hasher) {
    let panel = &app.panel;
    hash_debug(state, &panel.mode);
    panel.focused.hash(state);
    hash_debug(state, &panel.collapsed_blocks);
    hash_debug(state, &panel.expanded_blocks);
    panel.scroll.hash(state);
    hash_debug(state, &panel.selected);
    panel.selected_row.hash(state);
    hash_debug(state, &panel.drawer);
    hash_debug(state, &panel.accepted_folds);
    hash_debug(state, &panel.closed_folds);
    hash_debug(state, &panel.finish_confirm);
    let mut drafts: Vec<_> = panel.drafts.iter().collect();
    drafts.sort_by_key(|(key, _)| *key);
    for (key, editor) in drafts {
        hash_debug(state, key);
        hash_editor(state, editor);
    }
    panel.editing.hash(state);
    panel.drag_width.hash(state);
    panel.hollywood_hint.hash(state);
    hash_debug(state, &panel.update);
    hash_debug(state, &panel.stopped);
    panel.server_stopped_cmd.hash(state);
    hash_debug(state, &panel.server_managed);
    hash_debug(state, &panel.entered_studio);
    panel.active_chip.hash(state);
    panel.lot_studios_browse.hash(state);
    hash_debug(state, &panel.tell_target);
    panel.compose_cursor_role.hash(state);
    panel.plain_chrome.hash(state);
}

fn hash_actions(app: &App, state: &mut impl Hasher) {
    for pending in &app.actions.pending {
        pending.id.hash(state);
        pending.text.hash(state);
        pending.action.mark.hash(state);
    }
}

/// Every panel input that is not already carried by `view_inputs` or the
/// geometry/time fields of `CompositionKey`.
#[allow(clippy::too_many_arguments)]
pub(super) fn panel_inputs(
    app: &App,
    drawn_mode: crate::panel::PanelMode,
    mark: Option<&crate::studio::StudioKey>,
    cast_entries: usize,
    hollywood_key: Option<String>,
    overlay: bool,
    pane_refuses: bool,
    active_surface: bool,
) -> u64 {
    let mut h = hasher();
    hash_panel_state(app, &mut h);
    hash_debug(&mut h, &drawn_mode);
    hash_debug(&mut h, &app.studio.current);
    hash_debug(&mut h, &mark);
    cast_entries.hash(&mut h);
    hash_debug(&mut h, &app.panel_config.keys);
    hollywood_key.hash(&mut h);
    overlay.hash(&mut h);
    pane_refuses.hash(&mut h);
    active_surface.hash(&mut h);
    hash_actions(app, &mut h);
    hash_debug(&mut h, &app.shell.palette);
    finish(h)
}

/// Every Hollywood input that is not already carried by `view_inputs` or
/// the geometry/time fields of `CompositionKey`.
pub(super) fn hollywood_inputs(app: &App, opts: crate::hollywood::LayerOpts) -> u64 {
    let mut h = hasher();
    let hollywood = &app.hollywood;
    hash_debug(&mut h, &hollywood.mode);
    hash_debug(&mut h, &hollywood.selected);
    hash_debug(&mut h, &hollywood.section);
    hash_debug(&mut h, &hollywood.last_upper);
    hash_debug(&mut h, &hollywood.last_lower);
    hollywood.chip_index.hash(&mut h);
    hollywood.frame_scroll.hash(&mut h);
    hollywood.scroll.hash(&mut h);
    hash_debug(&mut h, &hollywood.compose_target);
    hash_editor(&mut h, &hollywood.input);
    hollywood.editing.hash(&mut h);
    hash_debug(&mut h, &hollywood.reply_to);
    hash_debug(&mut h, &hollywood.reply_kind);
    hash_debug(&mut h, &hollywood.reply_echoes);
    hollywood.next_reply_echo_seq.hash(&mut h);
    hash_debug(&mut h, &hollywood.view);
    hash_debug(&mut h, &hollywood.confirm);
    hollywood.pending.hash(&mut h);
    hollywood.seen_hollywood_seq.hash(&mut h);
    hollywood.server_stopped_cmd.hash(&mut h);
    hash_debug(&mut h, &hollywood.server_managed);
    hash_debug(&mut h, &hollywood.active_studio);
    hollywood.now_ms.hash(&mut h);
    hash_debug(&mut h, &opts);
    hash_debug(&mut h, &app.shell.palette);
    finish(h)
}

pub(super) fn combine(view: u64, chrome: u64) -> u64 {
    let mut h = hasher();
    view.hash(&mut h);
    chrome.hash(&mut h);
    finish(h)
}
