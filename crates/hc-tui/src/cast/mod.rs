//! The studio cast (U1): in studio mode the sidebar's agents section
//! becomes the current studio's people — a first row each, the rest
//! wrapped as needed, the focused person marked, closed people last —
//! and an `others` row that expands into herdr's own agent rows.
//! Everything the renderer needs is a borrow of the summaries plus the
//! terminal inventory's titles.

mod draw;
pub(crate) mod rows;
mod simple;

#[cfg(test)]
mod closed_tests;
#[cfg(test)]
mod deco_tests;
#[cfg(test)]
mod standby_tests;
#[cfg(test)]
#[path = "tests.rs"]
mod tests;

use std::collections::BTreeMap;

use ratatui::layout::Rect;

use crate::chrome::ClientShellConfig;
use crate::chrome::agents::{AgentRow, agent_row, ordered_agent_pane_ids};
use crate::chrome::snapshot::ClientShellSnapshot;
use crate::chrome::title_text::stripped_terminal_title;
use crate::panel::data::{MachineSummary, StudioLabel, StudioRef, spans_machines, studio_label};
use crate::studio::StudioKey;

pub(crate) use draw::render_cast;

/// What the cast draws with, built per frame: the current studio, its
/// position, the focused terminal and the stripped terminal titles.
pub(crate) struct CastView<'a> {
    /// The current studio — `None` while no machine's document lists
    /// one: the cast still draws, people-less, so the `others` group
    /// is where stray terminals land (U2's no-studio state).
    pub(crate) studio: Option<StudioRef<'a>>,
    /// The header's `id · machine` label pair — the machine part only
    /// exists while studios span machines.
    pub(crate) label: Option<StudioLabel>,
    /// Its position in the aggregate's order (0-based) and the studio
    /// count — the header's `<n>/<total>`.
    pub(crate) index: usize,
    pub(crate) total: usize,
    /// The focused terminal — its owner gets the active rows.
    pub(crate) focused_terminal: Option<&'a str>,
    /// `terminal → stripped title` for a person's second row.
    pub(crate) titles: BTreeMap<String, Option<String>>,
    /// The studio's shells (U2) — the `shells` group after the
    /// people, in shell-number order, on the studio's machine.
    pub(crate) shells: Vec<ShellRow>,
    /// Herdr's agents that are no studio person, studio shell or
    /// backlot-owned terminal — the `others` row's count and,
    /// expanded, its rows.
    pub(crate) others: Vec<AgentRow>,
    /// Whether `others` is expanded in place.
    pub(crate) others_expanded: bool,
    /// The working-mark spinner frame (~120 ms ticks).
    pub(crate) spin: usize,
    /// Current wall clock timestamp in milliseconds for idle/working durations.
    pub(crate) now_ms: u64,
    /// `true` when `StudioFocus::Studio(_)` owns focus rather than any role.
    pub(crate) studio_focused: bool,
    /// C1: no studio is current but more than one exists — the body's
    /// one dim line `select a studio (Enter on it)`.
    pub(crate) hint: bool,
    /// W1b: no studio is current, none runs a stage and no studio
    /// exists at all — the body's one dim line `stage stopped — s to
    /// start` instead of a blank cast.
    pub(crate) stopped: bool,
    /// Read-only role view (`stage` / `cat`).
    pub(crate) server_stopped: bool,
    /// Stopped server-managed core (`s` runs `backlot server start`).
    pub(crate) server_startable: bool,
    /// True while `WorkspaceRegion::Cast` owns keyboard focus.
    pub(crate) region_focused: bool,
    /// Focused row inside Cast when `region_focused` is true.
    pub(crate) cursor_target: Option<crate::focus::CastTarget>,
    /// Last-remembered Cast cursor drawn with faint `·` when unfocused.
    pub(crate) remembered_target: Option<crate::focus::CastTarget>,
    /// Active inline chip index for Cast (`←`/`→`).
    pub(crate) active_chip: Option<usize>,
    /// True in Babylon studio chrome (`!plain && !source_herdr`), which collapses closed roles to one line.
    pub(crate) studio_chrome: bool,
    /// `role.role → verified live terminal` for hit registration (`None` in pure
    /// draw unit tests that construct `CastView` without a live inventory).
    pub(crate) live_role_terminals: Option<BTreeMap<String, String>>,
}

/// Verify that `role.terminal` exists in `view.inventory`, is live (not closed
/// in `own_closed`, not a popup, not the client's own pane, not a stage/server
/// terminal), and for non-`"live"` role states (`lost`/`parked`), still carries
/// `backlot.studio` / `backlot.role` labels matching this role.
pub(crate) fn live_role_terminal_in_view(
    view: &hc_proto::watch::View,
    studio: &StudioKey,
    role: &backlot_model::summary::RoleSummary,
    own_closed: &BTreeMap<String, u64>,
    own_pane_id: Option<&str>,
) -> Option<String> {
    if matches!(role.state.as_str(), "closed" | "standby") {
        return None;
    }
    let addr = role.terminal.as_deref()?;
    if own_pane_id == Some(addr) {
        return None;
    }
    let term = view.inventory.get(addr)?;
    if term.labels.contains_key(crate::app::popup::POPUP_LABEL)
        || crate::panel::data::is_stage_terminal(term)
    {
        return None;
    }
    if own_closed.get(addr) == Some(&term.created_ms) {
        return None;
    }
    if !matches!(
        crate::sidebar::classify(term),
        crate::sidebar::Life::Live | crate::sidebar::Life::Pending
    ) {
        return None;
    }
    if role.state != "live" {
        let same_studio = term
            .labels
            .get(crate::shells::STUDIO_LABEL)
            .is_some_and(|s| s == &studio.id);
        let same_role = term
            .labels
            .get("backlot.role")
            .is_some_and(|r| r == &role.role);
        if !same_studio || !same_role {
            return None;
        }
    }
    Some(addr.to_owned())
}

impl<'a> CastView<'a> {
    /// Build the frame's cast: the studio `current` points at; with no
    /// current studio the only live one, so a single-studio lot is
    /// never blank (C1). With more than one and none current the body
    /// draws the `select a studio` hint. The cast always draws so the
    /// `others` row exists.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        machines: &'a [MachineSummary],
        snapshot: &'a ClientShellSnapshot,
        view: &'a hc_proto::watch::View,
        current: Option<&'a StudioKey>,
        local: Option<&'a str>,
        config: &'a ClientShellConfig,
        others_expanded: bool,
        focused: Option<&'a str>,
        spin: usize,
        now_ms: u64,
    ) -> CastView<'a> {
        let studios = crate::panel::data::studios(machines);
        let index = current.and_then(|key| studios.iter().position(|s| &s.key() == key));
        // C1: the cast explains itself. A current studio wins; with no
        // current studio exactly one live studio shows its cast; more
        // than one draws the `select a studio` hint.
        let live: Vec<usize> = studios
            .iter()
            .enumerate()
            .filter(|(_, studio)| studio.studio.state != "finished")
            .map(|(index, _)| index)
            .collect();
        let (index, studio, hint) = match index {
            Some(index) => (index, Some(studios[index]), false),
            None if live.len() == 1 => (live[0], Some(studios[live[0]]), false),
            _ => (0, None, !studios.is_empty()),
        };
        let multi = spans_machines(machines);
        let label = studio.map(|s| studio_label(&s.studio.id, s.machine, local, multi));
        // Every person of every studio is out of `others`, and so is
        // anything backlot owns: a `backlot.role` (a person, the
        // stage, Hollywood), a `backlot.shell` or a `backlot.studio`
        // label keeps a terminal out of the row. Remote people's
        // terminals arrive machine-qualified already.
        let mut seated: std::collections::BTreeSet<&str> = studios
            .iter()
            .flat_map(|s| s.studio.roles.iter())
            .filter_map(|role| role.terminal.as_deref())
            .collect();
        seated.extend(
            view.inventory
                .terminals()
                .values()
                .filter(|t| {
                    t.labels
                        .keys()
                        .any(|k| k == crate::shells::SHELL_LABEL || k.starts_with("backlot."))
                })
                .map(|t| t.address.as_str()),
        );
        let others = ordered_agent_pane_ids(snapshot, config.agent_panel_sort)
            .into_iter()
            .filter(|pane_id| !seated.contains(pane_id.as_str()))
            .filter_map(|pane_id| agent_row(snapshot, &pane_id, config, None))
            .collect();
        let titles = studio
            .map(|studio| {
                studio
                    .studio
                    .roles
                    .iter()
                    .filter_map(|role| role.terminal.clone())
                    .map(|terminal| {
                        let title = view
                            .inventory
                            .get(&terminal)
                            .and_then(|term| stripped_terminal_title(&term.title));
                        (terminal, title)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let shells = studio
            .map(|studio| {
                crate::shells::studio_shells(view, studio.machine, &studio.studio.id)
                    .into_iter()
                    .filter_map(|(n, address)| Some((n, view.inventory.get(&address)?)))
                    .map(|(n, term)| ShellRow {
                        n,
                        terminal: term.address.clone(),
                        program: term
                            .argv
                            .first()
                            .and_then(|a| a.rsplit('/').next())
                            .unwrap_or("shell")
                            .to_owned(),
                        title: stripped_terminal_title(&term.title),
                        cwd_tail: term
                            .cwd
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or(&term.cwd)
                            .to_owned(),
                        mark: shell_mark(term),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let live_role_terminals = Some(
            studio
                .map(|studio| {
                    let key = studio.key();
                    let empty_closed = BTreeMap::new();
                    studio
                        .studio
                        .roles
                        .iter()
                        .filter_map(|role| {
                            live_role_terminal_in_view(view, &key, role, &empty_closed, None)
                                .map(|addr| (role.role.clone(), addr))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        );
        CastView {
            studio,
            label,
            index,
            total: studios.len(),
            focused_terminal: focused,
            titles,
            shells,
            others,
            others_expanded,
            spin,
            now_ms,
            studio_focused: false,
            hint,
            stopped: false,
            server_stopped: false,
            server_startable: false,
            region_focused: false,
            cursor_target: None,
            remembered_target: None,
            active_chip: None,
            studio_chrome: config.studio_chrome,
            live_role_terminals,
        }
    }
}

/// One `shells`-group entry's data — everything the two display
/// lines need, resolved at build time.
pub(crate) struct ShellRow {
    /// `backlot.shell`'s number — `shell <n>`'s `<n>`.
    pub(crate) n: u32,
    /// The shell's terminal address.
    pub(crate) terminal: String,
    /// argv[0]'s basename — the right-aligned program.
    pub(crate) program: String,
    /// The stripped terminal title, when the shell set one.
    pub(crate) title: Option<String>,
    /// The working directory's last component.
    pub(crate) cwd_tail: String,
    /// The agent-status mark when the shell runs an agent — `None`
    /// for a plain shell, which shows a dim `$`.
    pub(crate) mark: Option<crate::studio::glyphs::Person>,
}

/// A shell's mark: the terminal's 7501 status word mapped to the
/// shared vocabulary — a shell's prompt is the user's.
fn shell_mark(term: &hc_proto::terminal::Terminal) -> Option<crate::studio::glyphs::Person> {
    use crate::studio::glyphs::Person;
    term.status
        .as_ref()
        .map(|status| match status.state.as_str() {
            "working" => Person::Working,
            "blocked" => Person::UserPrompt,
            "done" | "closed" => Person::Closed,
            _ => Person::Idle,
        })
}

/// The spaces:cast split in studio mode — the spaces section takes
/// only the rows it needs, at most a third of the sidebar height, and
/// the cast gets the rest. Replaces `expanded_sidebar_sections`'s
/// draggable split while the cast is up.
pub(crate) fn sections(area: Rect, spaces_needed: u16) -> (Rect, Rect) {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.is_empty() {
        return (Rect::default(), Rect::default());
    }
    let workspace = spaces_needed
        .min((content.height / 3).max(1))
        .clamp(1, content.height.saturating_sub(1).max(1));
    (
        Rect::new(content.x, content.y, content.width, workspace),
        Rect::new(
            content.x,
            content.y + workspace,
            content.width,
            content.height - workspace,
        ),
    )
}
