//! Reading the `backlot` document out of the watcher view: every
//! machine's copy, always a soft failure — a missing, malformed or
//! wrong-schema document is "no studios", never an on-screen error.

use backlot_model::summary::{SUMMARY_SCHEMA, StudioSummary, Summary};
use hc_proto::watch::{DocKey, View};

use crate::studio::StudioKey;

/// The document name every machine's stage publishes.
pub(crate) const DOCUMENT: &str = "backlot";

/// This core's `backlot` key — the opening decision reads only it.
pub(crate) fn key() -> DocKey {
    DocKey {
        machine: None,
        name: DOCUMENT.into(),
    }
}

/// One machine's parsed `backlot` document: `machine` is `None` for
/// this core and `Some(name)` for an added machine. A remote
/// machine's role terminals are stored machine-qualified
/// (`host-b/t7`) so every reader compares them against the
/// inventory's addresses directly.
#[derive(Clone)]
pub(crate) struct MachineSummary {
    pub machine: Option<String>,
    pub summary: Summary,
}

/// A studio inside the aggregate: its machine plus the document row.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StudioRef<'a> {
    pub machine: Option<&'a str>,
    pub studio: &'a StudioSummary,
}

impl StudioRef<'_> {
    /// The studio's stable identity across machines — the same id on
    /// two machines is two studios.
    pub(crate) fn key(&self) -> StudioKey {
        StudioKey {
            machine: self.machine.map(str::to_owned),
            id: self.studio.id.clone(),
        }
    }
}

/// Every machine's parsed `backlot` document — this core's first,
/// then each added machine in `machine.list` order. A machine whose
/// document is missing, unreadable or foreign-schema is absent:
/// blank, never an error.
pub(crate) fn summaries(view: &View) -> Vec<MachineSummary> {
    let mut out = Vec::new();
    if let Some(summary) = view
        .documents
        .get(&key())
        .and_then(|doc| parse(&doc.value, None))
    {
        out.push(MachineSummary {
            machine: None,
            summary,
        });
    }
    let mut seen = std::collections::BTreeSet::new();
    for machine in view.machines.iter().flatten() {
        let name = &machine.name;
        if !seen.insert(name.clone()) {
            continue;
        }
        let key = DocKey {
            machine: Some(name.clone()),
            name: DOCUMENT.into(),
        };
        if let Some(summary) = view
            .documents
            .get(&key)
            .and_then(|doc| parse(&doc.value, Some(name)))
        {
            out.push(MachineSummary {
                machine: Some(name.clone()),
                summary,
            });
        }
    }
    // A document slot the machine list does not name still counts —
    // the stage's summary is as good as the list knows it.
    let mut strays: Vec<&str> = view
        .documents
        .keys()
        .filter_map(|key| match key.machine.as_deref() {
            Some(machine) if !seen.contains(machine) && key.name == DOCUMENT => Some(machine),
            _ => None,
        })
        .collect();
    strays.sort_unstable();
    for machine in strays {
        let key = DocKey {
            machine: Some(machine.into()),
            name: DOCUMENT.into(),
        };
        if let Some(summary) = view
            .documents
            .get(&key)
            .and_then(|doc| parse(&doc.value, Some(machine)))
        {
            out.push(MachineSummary {
                machine: Some(machine.into()),
                summary,
            });
        }
    }
    out
}

/// This core's parsed document alone — Hollywood's cards and the
/// headline stay this core's. Tests only: the Call Sheet reads its
/// local document through `hollywood::rows::local_summary`.
#[cfg(test)]
pub(crate) fn local_summary(view: &View) -> Option<Summary> {
    view.documents
        .get(&key())
        .and_then(|doc| parse(&doc.value, None))
}

/// Every studio in display order: machine order, then document
/// order. Studio blocks group by machine for free.
pub(crate) fn studios(machines: &[MachineSummary]) -> Vec<StudioRef<'_>> {
    machines
        .iter()
        .flat_map(|machine| {
            machine.summary.studios.iter().map(move |studio| StudioRef {
                machine: machine.machine.as_deref(),
                studio,
            })
        })
        .collect()
}

/// The studio count across machines — the panel's title and the
/// collapsed strip's total.
pub(crate) fn studio_count(machines: &[MachineSummary]) -> usize {
    machines.iter().map(|m| m.summary.studios.len()).sum()
}

/// One studio of the aggregate by key.
pub(crate) fn studio<'a>(machines: &'a [MachineSummary], key: &StudioKey) -> Option<StudioRef<'a>> {
    studios(machines).into_iter().find(|s| &s.key() == key)
}

/// The machine this studio's roles run on: a `--machine` worker recorded
/// in the summary wins; otherwise the ledger endpoint (`None` is the hub's
/// own machine). This is deliberately not just `StudioKey.machine`, which
/// names where the ledger lives.
pub(crate) fn execution_machine(
    key: &StudioKey,
    studio: &backlot_model::summary::StudioSummary,
) -> Option<String> {
    studio
        .machine
        .clone()
        .filter(|machine| !machine.is_empty())
        .or_else(|| key.machine.clone())
}

/// Whether the wrap report is still owed on a ready-to-finish studio
/// (R3-3): every task is accepted but `next` is the `node report`
/// step — the director's (or producer's) wrap-up has not landed yet.
/// Both surfaces draw the dim `report pending` line off this, and an
/// early `f` finish confirm warns with it.
pub(crate) fn report_pending(studio: &backlot_model::summary::StudioSummary) -> bool {
    studio.ready_to_finish
        && studio
            .next
            .as_deref()
            .is_some_and(|next| next.starts_with("node report"))
}

/// The studio's own next step, in plain words: no requirement yet,
/// tasks in review, or every task accepted. Everything else is calm
/// and has none.
pub(crate) fn next_step(studio: &StudioSummary) -> Option<&'static str> {
    if studio.state == "finished" {
        return None;
    }
    if studio.requirement_version == 0 {
        Some("tell the producer what to build")
    } else if studio.open_reviews > 0 {
        Some("director reviewing")
    } else if studio.tasks_total > 0 && studio.tasks_done == studio.tasks_total {
        Some("finish (f)")
    } else {
        None
    }
}

/// Whether studios come from more than one machine — headers name
/// the machine only then; one machine draws exactly like before.
pub(crate) fn spans_machines(machines: &[MachineSummary]) -> bool {
    machines
        .iter()
        .filter(|m| !m.summary.studios.is_empty())
        .count()
        > 1
}

/// A studio's header text pair: the `id · machine` label, its bare
/// id and its bare machine — the machine narrows first but is never
/// dropped whole while one is set (A8.3).
#[derive(Debug, Clone)]
pub(crate) struct StudioLabel {
    /// `id · machine`, or `id` alone.
    pub full: String,
    /// The studio id.
    pub id: String,
    /// The machine name when one is labelled.
    pub machine: Option<String>,
}

impl StudioLabel {
    /// The label at `width` (A8.3): `id · machine` when it fits;
    /// else the machine truncated to a floor of four chars plus `…`
    /// (`beta-tools · hos…`); else the separator shortens to `@`
    /// (`beta-tools@hos…`) and the id truncates last
    /// (`beta-too…@hos…`). Without a machine it is the id truncated.
    pub(crate) fn fit(&self, width: usize) -> String {
        use crate::chrome::text::{display_width, truncate_end};
        if display_width(&self.full) <= width {
            return self.full.clone();
        }
        let Some(machine) = self.machine.as_deref() else {
            return truncate_end(&self.id, width);
        };
        // Step 2: `id · <mach…>` — the machine keeps four chars.
        let m = truncate_end(machine, 5); // 4 chars + `…`
        let with_dots = format!("{} · {}", self.id, m);
        if display_width(&with_dots) <= width {
            return with_dots;
        }
        // Step 3: `id@<mach…>` — the separator shortens.
        let at = format!("{}@{}", self.id, m);
        if display_width(&at) <= width {
            return at;
        }
        // Step 4: the id itself truncates inside `id@mach…`.
        let room = width.saturating_sub(display_width(&format!("@{m}")));
        format!("{}@{}", truncate_end(&self.id, room), m)
    }
}

/// A studio's short kind tag for the Lot and the Call Sheet (0.5 phase
/// C2): `fix`, `feat`, `inv`, `rev` — `None` for a kindless studio, so
/// nothing draws beside its title.
pub(crate) fn kind_tag(kind: Option<backlot_model::event::StudioKind>) -> Option<&'static str> {
    use backlot_model::event::StudioKind;
    kind.map(|k| match k {
        StudioKind::Fix => "fix",
        StudioKind::Feature => "feat",
        StudioKind::Investigate => "inv",
        StudioKind::Review => "rev",
    })
}

/// A studio's header text: `id`, or `id · machine`. A remote studio
/// names its machine always (R3-N1) — `· host-b` is the only cue its
/// terminals run off-core; the local name still reads only while the
/// aggregate spans machines.
pub(crate) fn studio_label(
    id: &str,
    machine: Option<&str>,
    local: Option<&str>,
    multi: bool,
) -> StudioLabel {
    match machine.or_else(|| local.filter(|_| multi)) {
        Some(machine) => StudioLabel {
            full: format!("{id} · {machine}"),
            id: id.to_string(),
            machine: Some(machine.to_string()),
        },
        None => StudioLabel {
            full: id.to_string(),
            id: id.to_string(),
            machine: None,
        },
    }
}

/// The label and owner of a `next` step held for the person's answer.
/// The summary spells it `<label> — <owner>, waiting on your answer
/// to ask #<seq>`; the owner key is the part before that first comma.
fn held_next_step(next: &str) -> Option<(&str, &str)> {
    let (label, owner) = next.rsplit_once(" — ")?;
    owner
        .contains(", waiting on your answer to ask #")
        .then(|| (label, owner.split(',').next().unwrap_or(owner)))
}

/// A document can be written in the beat between the ask opening and
/// the stage clearing the now-held `owed` attention. That attention is
/// no longer a person-facing `needs you`: the producer's open ask is.
/// Normalize it away at the document boundary so every panel surface
/// agrees, including documents from a stage one fix behind.
fn clear_held_owed_attention(summary: &mut Summary) {
    for studio in &mut summary.studios {
        let Some((label, owner)) = studio.next.as_deref().and_then(held_next_step) else {
            continue;
        };
        // Only the raise for the held step itself: an `owed` raise for
        // another step the same role owes is still the person's.
        let held_detail = format!("{label} still owed: ");
        for role in studio.roles.iter_mut().filter(|r| r.role == owner) {
            if role.attention.as_deref() != Some("owed")
                || !role
                    .attention_detail
                    .as_deref()
                    .is_some_and(|d| d.starts_with(&held_detail))
            {
                continue;
            }
            role.attention = None;
            role.attention_class = None;
            role.attention_user = false;
            role.attention_seq = None;
            role.attention_detail = None;
            role.attention_target = None;
            studio.waiting = studio.waiting.saturating_sub(1);
        }
    }
}

/// Parse one machine's document: only `schema == "backlot/1"` parses
/// — an unknown schema is a document for a different client
/// generation, not for us. An unrecognised `work` value on a live
/// person degrades to waiting (a newer stage may know states this
/// client does not) — the rest of the document still parses. A
/// remote machine's role terminals come back machine-qualified.
fn parse(value: &serde_json::Value, machine: Option<&str>) -> Option<Summary> {
    let mut value = value.clone();
    if let Some(studios) = value.get_mut("studios").and_then(|s| s.as_array_mut()) {
        for role in studios.iter_mut().flat_map(|st| {
            st.get_mut("roles")
                .and_then(|r| r.as_array_mut())
                .into_iter()
                .flatten()
        }) {
            match role.get("work").and_then(|w| w.as_str()) {
                Some("working" | "waiting" | "blocked") | None => {}
                Some(_) => {
                    role["work"] = serde_json::Value::from("waiting");
                }
            }
        }
    }
    let mut summary: Summary = serde_json::from_value(value).ok()?;
    if summary.schema != SUMMARY_SCHEMA {
        return None;
    }
    clear_held_owed_attention(&mut summary);
    if let Some(machine) = machine {
        for role in summary
            .studios
            .iter_mut()
            .flat_map(|studio| studio.roles.iter_mut())
        {
            if let Some(terminal) = role.terminal.take() {
                role.terminal = Some(format!("{machine}/{terminal}"));
            }
        }
    }
    Some(summary)
}

/// Whether `term` is a stage or server terminal — its own name, or the
/// `backlot.role=stage|server` label.
pub(crate) fn is_stage_terminal(term: &hc_proto::terminal::Terminal) -> bool {
    matches!(
        term.name.as_deref(),
        Some("backlot-stage" | "backlot-server")
    ) || matches!(
        term.labels.get("backlot.role").map(String::as_str),
        Some("stage" | "server")
    )
}

/// Whether the inventory shows a live `backlot-stage` or `backlot-server`
/// terminal on `machine` (`None` is this core).
pub(crate) fn stage_terminal_live(view: &View, machine: Option<&str>) -> bool {
    view.inventory.terminals().values().any(|t| {
        matches!(t.name.as_deref(), Some("backlot-stage" | "backlot-server"))
            && t.state == "live"
            && t.address.split_once('/').map(|(m, _)| m) == machine
    })
}

/// Valid, unexpired `backlot-lease` document on `machine` at `now_ms`.
/// Fails closed on missing, errored, null, malformed, wrong-schema,
/// zero/excess TTL, future-skewed, or expired documents.
pub(crate) fn valid_lease_at(
    view: &View,
    machine: Option<&str>,
    now_ms: u64,
) -> Option<backlot_model::lease_wire::ServerLeaseDoc> {
    let key = DocKey {
        machine: machine.map(str::to_owned),
        name: backlot_model::lease_wire::LEASE_DOC_NAME.into(),
    };
    let doc = view.documents.get(&key)?;
    if doc.error.is_some() || doc.value.is_null() {
        return None;
    }
    let lease: backlot_model::lease_wire::ServerLeaseDoc =
        serde_json::from_value(doc.value.clone()).ok()?;
    lease.is_live_at(now_ms).then_some(lease)
}

/// Whether `machine` (`None` is this core) has a live producer at `now_ms`:
/// either a live `backlot-stage`/`backlot-server` terminal or a valid
/// `backlot-lease` document.
#[cfg(test)]
pub(crate) fn stage_running_at(view: &View, machine: Option<&str>, now_ms: u64) -> bool {
    stage_terminal_live(view, machine) || valid_lease_at(view, machine, now_ms).is_some()
}

/// Whether `machine` (`None` is this core) has a live producer right now.
#[cfg(test)]
pub(crate) fn stage_running(view: &View, machine: Option<&str>) -> bool {
    stage_running_at(view, machine, crate::update_state::now_ms())
}

/// `true` when `backlot-cat` exists on `machine`'s core (not error/null).
pub(crate) fn has_catalog_doc(view: &View, machine: Option<&str>) -> bool {
    let key = DocKey {
        machine: machine.map(str::to_owned),
        name: backlot_model::req_wire::CAT_DOC_NAME.into(),
    };
    view.documents
        .get(&key)
        .is_some_and(|d| d.error.is_none() && !d.value.is_null())
}

/// Parsed `backlot-cat` catalog document on `machine`'s core.
pub(crate) fn catalog(
    view: &View,
    machine: Option<&str>,
) -> Option<backlot_model::req_catalog::CatalogDoc> {
    let key = DocKey {
        machine: machine.map(str::to_owned),
        name: backlot_model::req_wire::CAT_DOC_NAME.into(),
    };
    let doc = view.documents.get(&key)?;
    if doc.error.is_some() || doc.value.is_null() {
        return None;
    }
    serde_json::from_value(doc.value.clone()).ok()
}

/// `true` when `backlot-cat` exists on the core while the server/stage
/// terminal is gone (B2 stopped-server condition).
#[cfg(test)]
pub(crate) fn server_stopped(view: &View, machine: Option<&str>) -> bool {
    has_catalog_doc(view, machine) && !stage_running(view, machine)
}

/// One-line start command notice shown when the server terminal is stopped.
pub(crate) fn stopped_server_line(session: Option<&str>, max_width: Option<usize>) -> String {
    let sess = session.unwrap_or(backlot_stage::server_cfg::DEFAULT_SERVER_SESSION);
    if sess == backlot_stage::server_cfg::DEFAULT_SERVER_SESSION {
        if max_width.is_none_or(|w| w >= 104) {
            "server stopped · systemctl --user start backlot-server.service or backlot server start --session backlot".to_owned()
        } else if max_width.is_none_or(|w| w >= 62) {
            "server stopped · systemctl --user start backlot-server.service".to_owned()
        } else if max_width.is_none_or(|w| w >= 55) {
            "server stopped · backlot server start --session backlot".to_owned()
        } else if max_width.is_none_or(|w| w >= 45) {
            "systemctl --user start backlot-server.service".to_owned()
        } else {
            "backlot server start --session backlot".to_owned()
        }
    } else {
        let full = format!("server stopped · backlot server start --session {sess}");
        if max_width.is_none_or(|w| w >= full.len()) {
            full
        } else {
            format!("backlot server start --session {sess}")
        }
    }
}
