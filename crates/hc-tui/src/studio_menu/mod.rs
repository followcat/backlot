//! The studio context-menu model (S3 §1): the row kinds the dock,
//! the Call Sheet and `Ctrl+B m` open a menu for, each target's item
//! list in the spec's order and the action one press runs. Pure
//! data — the app fills the target facts from the same summary the
//! row drew from, so a menu always matches its row.

use backlot_model::state::TaskStatus;
use backlot_model::summary::{RoleSummary, StudioSummary, TaskSummary};

use crate::studio::StudioKey;

/// The producer's `MenuRole` for a finished studio's menu — the
/// document's own row when it lists one, so a producer reopened after
/// the finish reads live and the menu can offer `Focus producer`
/// instead of a reopen it does not need (A12). The fixed seat still
/// synthesises its row when the document lists none (a finished
/// studio lists people as closed). `resumable` stays on either way:
/// a fixed seat reopens without a saved session, the same rule a
/// closed-person row uses, and a live seat never consults it.
fn producer_role(summary: &StudioSummary) -> Option<MenuRole> {
    if let Some(role) = summary.roles.iter().find(|r| r.role == "producer") {
        let mut role = MenuRole::from(role);
        role.resumable = true;
        return Some(role);
    }
    Some(MenuRole {
        role: "producer".into(),
        name: "producer".into(),
        state: "closed".into(),
        resumable: true,
        task: None,
        terminal: None,
        runner: None,
        model: None,
        effort: None,
        attention_seq: None,
        attention: None,
        attention_user: false,
        can_answer_prompt: true,
        attention_target: None,
        permits: Vec::new(),
    })
}

/// A role the menu addresses, copied from the summary — the model
/// owns its facts so a menu outlives the publish it was opened from.
#[derive(Debug, Clone)]
pub(crate) struct MenuRole {
    /// The role key `backlot` commands take (`producer`, `actor-alice`).
    pub role: String,
    /// The display name (`alice`) — the `Tell <name>` labels read it.
    pub name: String,
    /// `live` / `closed` / `lost`.
    pub state: String,
    /// A closed role with a saved session reopens.
    pub resumable: bool,
    /// The task the role works, when an actor is cast.
    pub task: Option<String>,
    /// Its live terminal, machine-qualified.
    pub terminal: Option<String>,
    /// The identity it plays now — `Recast…` starts from these.
    pub runner: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// An open attention's seq — `Clear stale attention #<seq>`.
    pub attention_seq: Option<u64>,
    /// The open attention's reason, if any (`launch refused`, `permission prompt`, …).
    pub attention: Option<String>,
    /// A user-owned prompt (`y`/`d`); `false` is director-routed (D9).
    pub attention_user: bool,
    /// Whether the runner can answer its own prompt — `false` hides the
    /// `Allow`/`Deny` items, which would send nothing.
    pub can_answer_prompt: bool,
    /// The uncapped prompt target used by the approval dialog.
    pub attention_target: Option<String>,
    /// Active permission grants shown by `Permissions…`.
    pub permits: Vec<backlot_model::summary::PermitSummary>,
}

impl From<&RoleSummary> for MenuRole {
    fn from(role: &RoleSummary) -> MenuRole {
        MenuRole {
            role: role.role.clone(),
            name: role.name.clone(),
            state: role.state.clone(),
            resumable: role.resumable,
            task: role.task.clone(),
            terminal: role.terminal.clone(),
            runner: role.runner.clone(),
            model: role.model.clone(),
            effort: role.effort.clone(),
            attention_seq: role.attention_seq,
            attention: role.attention.clone(),
            attention_user: role.attention_user,
            can_answer_prompt: role.can_answer_prompt,
            attention_target: role
                .attention_target
                .clone()
                .or(role.attention_detail.clone()),
            permits: role.permits.clone(),
        }
    }
}

impl MenuRole {
    /// `studio::live_terminal`'s rule on the menu's own copy: live
    /// with a terminal to land on.
    fn live_terminal(&self) -> Option<&str> {
        match self.state.as_str() {
            "live" => self.terminal.as_deref(),
            _ => None,
        }
    }

    /// The three fixed seats `close` cannot release (L1): their rows
    /// offer restart/recast instead, never `Close`.
    pub(crate) fn fixed_seat(&self) -> bool {
        backlot_model::roles::is_fixed(self.role.as_str())
    }

    /// The runner keeps a resumable session, so a restart defaults to
    /// `Resume its session`. `false` when the runner is unknown — the
    /// dialog then starts on `Fresh start`.
    /// The person's display title: fixed seats use the badge table's
    /// title (`Supervising Producer`), actors their candidate name.
    pub(crate) fn title(&self) -> String {
        match crate::studio::glyphs::RoleBadge::of_role(&self.role) {
            Some(crate::studio::glyphs::RoleBadge::Supervisor) => {
                "Supervising Producer · 监制".into()
            }
            _ => self.name.clone(),
        }
    }

    pub(crate) fn runner_resumes(&self) -> bool {
        self.runner
            .as_deref()
            .and_then(backlot_model::caps::get)
            .is_some_and(|caps| !matches!(caps.resume, backlot_model::caps::Resume::None))
    }
}

/// A task row's facts — the pause/resume arms read `status`, the
/// priority items read `priority`.
#[derive(Debug, Clone)]
pub(crate) struct MenuTask {
    pub id: String,
    pub status: TaskStatus,
    pub priority: backlot_model::event::Priority,
}

impl From<&TaskSummary> for MenuTask {
    fn from(task: &TaskSummary) -> MenuTask {
        MenuTask {
            id: task.id.clone(),
            status: task.status,
            priority: task.priority,
        }
    }
}

/// Which spec row the menu belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuKind {
    /// A studio header, frame or strip — the studio items.
    Studio,
    /// A live person with no open prompt.
    Role,
    /// A person at a user-owned prompt (y/d).
    Prompt,
    /// A person at a director-routed prompt (D9).
    DirPrompt,
    /// A closed or lost person.
    Closed,
    /// A fixed role cast on the studio but not started yet.
    Standby,
    /// A task row.
    Task,
    /// A Call Sheet card row.
    Card,
    /// A machine's stage row (Call Sheet `STAGE STOPPED`).
    Stage,
    /// The lot pill's quick menu (S5 §2.3) — lot-wide surfaces,
    /// not one studio's.
    Lot,
    /// An endpoint sidebar machine row (U6c) — install/upgrade,
    /// the stage and `New studio here`, plus the endpoint ops.
    Machine,
    /// A Call Sheet `Headline` or `Talk(seq)` row — read entry or
    /// focus the raw `bl-hollywood` terminal.
    Hollywood(Option<u64>),
    /// The Call Sheet `Title` row — change Hollywood's agent, focus
    /// or restart.
    HollywoodTitle,
    /// Every machine's finished studios and archives (`shelf`).
    Shelf,
    /// A Studio Dock `Talk(studio, seq)` row — read message/report
    /// body or act on its studio.
    StudioTalk(u64),
}

/// What the machine menu knows about `backlot` there — the
/// installed version, a confirmed absence, or "not yet probed".
#[derive(Debug, Clone)]
pub(crate) enum MenuBacklot {
    /// `backlot --version` (or the machine's document) answered.
    Installed(String),
    /// The locate probe says there is no `backlot` on the machine.
    Missing,
    /// Probing or not yet asked — the install item dims.
    Unknown,
}

/// What one press does — the app maps it to an action, a dialog or a
/// navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StudioAct {
    /// Enter's act — focus the row's live terminal (producer on a
    /// studio row).
    FocusTerminal,
    /// `p` — the peek screen.
    Peek,
    /// `v` on the studio — the Call Sheet / Task & Delivery Sheet.
    Sheet,
    /// `v` on a task — the Task & Delivery Sheet.
    TaskSheet,
    /// `y`/`d` on a user-owned prompt — `backlot approve` direct.
    Decide(bool),
    /// Allow and remember this prompt for a role or the studio.
    /// Read the grants reaching this role (`backlot permit list --role`).
    Permissions,
    /// D9's override — a director-routed prompt the user answers
    /// after the confirm dialog.
    DirOverride(bool),
    /// `task <verb>` through the reason dialog (pause/resume/abandon)
    /// or directly (takeover's reason is optional — still dialogged).
    TaskVerb(&'static str),
    /// `priority --level` direct.
    Priority(backlot_model::event::Priority),
    /// `reopen --person` direct.
    Reopen,
    /// `restart --person [--fresh]` through the two-choice dialog.
    Restart,
    /// The recast picker — runner, then model, then effort.
    Recast,
    /// `Edit cast…` — the effective cast in `$EDITOR`, checked with
    /// `studio cast set --dry-run`, recorded on confirm.
    EditCast,
    /// `studio prune <studio>` after its `--dry-run` confirmation.
    Prune,
    /// The machine's archived studios — the restore list dialog.
    Archived,
    /// `close --person` through the confirm dialog.
    Close,
    /// `attention clear <seq>` through the confirm dialog.
    ClearAttention,
    /// `stage start` direct.
    StageStart,
    /// `stage stop` (G1) through the confirm dialog — a machine-wide
    /// action, so only the machine row's menu offers it.
    StageStop,
    /// S1: the machine's live stage terminal, opened as the read-only
    /// observe-only peek — `stage log`.
    StageLog,
    /// W1: fold or unfold the machine's `finished (n)` group in the
    /// machines tree — the keyboard path the tree's own row gives the
    /// mouse.
    ToggleFinishedGroup,
    /// `studio finish` through the reason dialog (reason optional).
    Finish,
    /// `studio finish` (if live) + `studio prune` through confirmation.
    DeleteStudio,
    /// `tell <role> --text` through the Tell dialog.
    Tell,
    /// `req revise --stdin` through the Revise dialog.
    Revise,
    /// `records --studio` — the actor-records read (view).
    Records,
    /// `card apply` direct.
    CardApply,
    /// `card show` — the details view.
    CardShow,
    /// `card cancel` through the reason dialog (reason optional).
    CardCancel,
    /// The lot menu's `Open Call Sheet` — the expanded band.
    CallSheet,
    /// The lot menu's `Toggle Studio Dock`.
    ToggleDock,
    /// The lot menu's `New studio…` — S4's dialog.
    NewStudio,
    /// The lot menu's `Hollywood settings…` — Settings' Studio
    /// section, where the `[hollywood]` rows live.
    HollywoodSettings,
    /// `backlot stage stop && stage start` on the machine — the
    /// upgrade follow-up and the menu's restart item (U6c).
    StageRestart,
    /// Install or upgrade `backlot` on the machine through the
    /// official installer — a popup on remote, the update flow
    /// locally; managed binaries refuse first (W2).
    MachineInstall,
    /// Open Settings → Agent skill filtered to this machine.
    MachineSkill,
    /// `machine.connect` on an unreachable endpoint.
    MachineConnect,
    /// `machine.rename` — the same dialog the herdr menu opens.
    MachineRename,
    /// `machine.rm` — the same confirm the herdr menu opens.
    MachineRemove,
    /// `machine.add` — the Local row's own op.
    MachineAdd,
    /// `hollywood show <seq>` — open the report or message in `CardView`.
    HollywoodShow,
    /// Focus the raw `bl-hollywood` terminal.
    FocusHollywood,
    /// Switch Hollywood's agent by make-before-break handoff (or setup offline).
    SwitchHollywood,
    /// `report show --file <rel> --studio <s>` — open a studio
    /// exchange entry in `CardView`.
    ReportShow,
    /// The finished & archived studios menu — every machine's ended
    /// studios and archives, wherever the Call Sheet or the lot is.
    Shelf,
    /// One row of that menu — an index into `StudioMenu::shelf`.
    ShelfEntry(u16),
}

/// One row of the finished & archived studios menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShelfEntry {
    /// A finished studio — opens its finished-studio menu.
    Finished(StudioKey),
    /// A machine's archived studios — opens the restore list.
    Archived {
        machine: Option<String>,
        count: usize,
    },
}

/// One menu line.
#[derive(Debug, Clone)]
pub(crate) struct StudioItem {
    /// The row text — key hints live inside it (`Allow prompt (y)`).
    pub label: String,
    /// The single key that fires it while the menu is open.
    pub key: Option<char>,
    /// A dim reason (`no terminal`, `current`, `unreachable`) —
    /// `None` rows are live; `Some` rows draw dim and do nothing.
    pub dim: Option<String>,
    /// `ready_to_finish`'s finish item draws teal.
    pub teal: bool,
    /// What a press runs.
    pub act: StudioAct,
}

/// The menu's target — the row plus the facts its items need.
#[derive(Debug, Clone)]
pub(crate) struct StudioMenu {
    pub kind: MenuKind,
    /// The studio — a Stage row's menu belongs to no studio.
    pub studio: Option<StudioKey>,
    /// The role the row names (Role/Prompt/DirPrompt/Closed rows).
    pub role: Option<MenuRole>,
    /// The task the row names (Task rows, and an actor's own task).
    pub task: Option<MenuTask>,
    /// The card id (Card rows).
    pub card: Option<String>,
    /// The machine's stage is down — a studio shows `Start stage` and
    /// the machine row swaps restart/stop for `Start the stage`.
    pub stage_down: bool,
    /// The machine is unreachable — every action dims.
    pub offline: bool,
    /// `studio.finished` landed: the studio ended and every role was
    /// released. `ready_to_finish` reads `state: "finished"` too, so
    /// this is `finished && !ready_to_finish` — the studio menu swaps
    /// its dead Finish and Focus rows for the producer's reopen.
    pub finished: bool,
    /// `ready_to_finish` — the Finish item draws teal.
    pub ready: bool,
    /// No requirement and no tasks — the finish dialog says so and
    /// passes `--force` (L5).
    pub empty: bool,
    /// The requirement version — the Revise title counts `v<n> →
    /// v<n+1>`.
    pub req_version: u32,
    /// Current requirement's studio-relative path (`req/v<n>.md`), if
    /// published in the summary.
    pub req_file: Option<String>,
    /// A Stage row's machine — studio rows derive theirs from
    /// `studio.machine` instead.
    pub machine: Option<String>,
    /// A Machine row's `backlot` fact (U6c) — `None` on every other
    /// kind.
    pub backlot: Option<MenuBacklot>,
    /// The newest known release (`0.2.4`, no `v`) — the
    /// `Upgrade backlot to v<latest>` label reads it.
    pub latest: Option<String>,
    /// Studio-relative file path on a `StudioTalk` row (`messages/…`
    /// or `reports/…`).
    pub talk_file: Option<String>,
    /// Clamp horizontally left of any beside-Dock when opened outside
    /// the Dock (`R3-M12`: Lot Pill, Call Sheet, Sidebar, `Ctrl+B m`).
    pub clamp_outside_dock: bool,
    /// W1: the machine's finished studios the tree folds — a Machine
    /// row offers `Finished studios (n)` only while above zero.
    pub finished_count: usize,
    /// That group is unfolded for the machine.
    pub finished_open: bool,
    /// `true` when `machine`'s core dir carries `server-pointer.json`.
    pub server_managed: bool,
    /// `MenuKind::Shelf`'s rows, in menu order.
    pub shelf: Vec<ShelfEntry>,
}

impl StudioMenu {
    /// Mark this menu as opened from inside the Dock itself so it
    /// clamps to the full frame width rather than left of `dock_reserve`.
    pub(crate) fn inside_dock(mut self) -> Self {
        self.clamp_outside_dock = false;
        self
    }

    /// The machine stage acts run on — a Stage row's own, else the
    /// studio's.
    pub(crate) fn machine(&self) -> Option<&str> {
        self.machine
            .as_deref()
            .or_else(|| self.studio.as_ref().and_then(|k| k.machine.as_deref()))
    }

    /// A studio row's menu (header, block, strip, Call Sheet frame).
    /// A finished studio carries its producer's `MenuRole`, so the
    /// reopen row runs the same people-reopen path a closed-person
    /// row does — the sidebar and the band have no person rows of
    /// their own, so this menu is that person's only entry.
    pub(crate) fn studio(
        key: &StudioKey,
        summary: &StudioSummary,
        stage_down: bool,
        offline: bool,
    ) -> StudioMenu {
        // `ready_to_finish` also reads `state: "finished"`; only a
        // studio past it has really ended.
        let finished = summary.state == "finished" && !summary.ready_to_finish;
        StudioMenu {
            kind: MenuKind::Studio,
            studio: Some(key.clone()),
            role: if finished {
                producer_role(summary)
            } else {
                None
            },
            task: None,
            card: None,
            stage_down,
            offline,
            finished,
            ready: summary.ready_to_finish,
            empty: summary.requirement_version == 0 && summary.tasks_total == 0,
            req_version: summary.requirement_version,
            req_file: summary.req_file.clone(),
            machine: None,
            backlot: None,
            latest: None,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// A person row's menu — the kind follows the row's own state:
    /// a live role at a user prompt is `Prompt`, at a director
    /// prompt `DirPrompt`, otherwise `Role`; closed/lost is `Closed`.
    pub(crate) fn role(key: &StudioKey, role: &RoleSummary, offline: bool) -> StudioMenu {
        let kind = match role.state.as_str() {
            "live" if role.attention_seq.is_some() && role.attention_user => MenuKind::Prompt,
            "live" if crate::studio::is_dir_prompt(role) => MenuKind::DirPrompt,
            "live" => MenuKind::Role,
            "standby" => MenuKind::Standby,
            _ => MenuKind::Closed,
        };
        let role = MenuRole::from(role);
        StudioMenu {
            kind,
            studio: Some(key.clone()),
            role: Some(role),
            task: None,
            card: None,
            stage_down: false,
            offline,
            finished: false,
            ready: false,
            empty: false,
            req_version: 0,
            req_file: None,
            machine: None,
            backlot: None,
            latest: None,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// A task row's menu.
    pub(crate) fn task(key: &StudioKey, task: &TaskSummary, offline: bool) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Task,
            studio: Some(key.clone()),
            role: None,
            task: Some(MenuTask::from(task)),
            card: None,
            stage_down: false,
            offline,
            finished: false,
            ready: false,
            empty: false,
            req_version: 0,
            req_file: None,
            machine: None,
            backlot: None,
            latest: None,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// A card row's menu on `machine` (`None` for local).
    pub(crate) fn card_on(machine: Option<String>, id: &str, offline: bool) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Card,
            studio: None,
            role: None,
            task: None,
            card: Some(id.to_owned()),
            stage_down: false,
            offline,
            finished: false,
            ready: false,
            empty: false,
            req_version: 0,
            req_file: None,
            machine,
            backlot: None,
            latest: None,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// A Call Sheet card row's menu.
    pub(crate) fn card(id: &str) -> StudioMenu {
        Self::card_on(None, id, false)
    }

    /// The finished & archived studios menu over `entries`.
    pub(crate) fn shelf(entries: Vec<ShelfEntry>) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Shelf,
            shelf: entries,
            ..StudioMenu::lot()
        }
    }

    /// The lot pill's menu (S5 §2.3): the whole lot's quick actions —
    /// no studio, role, task or card facts.
    pub(crate) fn lot() -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Lot,
            studio: None,
            role: None,
            task: None,
            card: None,
            stage_down: false,
            offline: false,
            finished: false,
            ready: false,
            empty: false,
            req_version: 0,
            req_file: None,
            machine: None,
            backlot: None,
            latest: None,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// An endpoint sidebar machine row's menu (U6c) — `None` is the
    /// Local endpoint. `backlot`, `stage_down` and `latest` decide
    /// which of install/upgrade/stage items the row offers.
    pub(crate) fn machine_row(
        machine: Option<String>,
        backlot: MenuBacklot,
        stage_down: bool,
        offline: bool,
        latest: Option<String>,
    ) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Machine,
            studio: None,
            role: None,
            task: None,
            card: None,
            stage_down,
            offline,
            finished: false,
            ready: false,
            empty: false,
            req_version: 0,
            req_file: None,
            machine,
            backlot: Some(backlot),
            latest,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// W1: record the machine's finished studios so the Machine menu
    /// offers the fold its tree row gives the mouse.
    pub(crate) fn with_finished(mut self, count: usize, open: bool) -> StudioMenu {
        self.finished_count = count;
        self.finished_open = open;
        self
    }

    pub(crate) fn with_server_managed(mut self, server_managed: bool) -> StudioMenu {
        self.server_managed = server_managed;
        self
    }

    /// A finished studio the document no longer lists — the ledger's
    /// `studio list --json` named it. The menu is the finished list
    /// with a closed fixed producer seat, so `Reopen producer` works;
    /// the requirement items stay (an unknown version reads as none).
    pub(crate) fn finished_unknown(key: &StudioKey, stage_down: bool, offline: bool) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Studio,
            studio: Some(key.clone()),
            role: Some(MenuRole {
                role: "producer".into(),
                name: "producer".into(),
                state: "closed".into(),
                resumable: true,
                task: None,
                terminal: None,
                runner: None,
                model: None,
                effort: None,
                attention_seq: None,
                attention: None,
                attention_user: false,
                can_answer_prompt: true,
                attention_target: None,
                permits: Vec::new(),
            }),
            task: None,
            card: None,
            stage_down,
            offline,
            finished: true,
            ready: false,
            empty: false,
            req_version: 0,
            req_file: None,
            machine: None,
            backlot: None,
            latest: None,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// A Call Sheet `STAGE STOPPED` row's menu — `Start stage` alone.
    pub(crate) fn stage(offline: bool) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Stage,
            studio: None,
            role: None,
            task: None,
            card: None,
            stage_down: true,
            offline,
            finished: false,
            ready: false,
            empty: false,
            req_version: 0,
            req_file: None,
            machine: None,
            backlot: None,
            latest: None,
            talk_file: None,
            clamp_outside_dock: true,
            finished_count: 0,
            finished_open: false,
            server_managed: false,
            shelf: Vec::new(),
        }
    }

    /// A Call Sheet `Headline` or `Talk(seq)` row's menu — reads the
    /// entry or focuses `bl-hollywood`.
    pub(crate) fn hollywood(seq: Option<u64>) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::Hollywood(seq),
            // The overseer's own seat: `Restart Hollywood` runs its
            // ledger command, with no studio behind it.
            role: Some(MenuRole {
                role: "hollywood".into(),
                name: "Hollywood".into(),
                state: "live".into(),
                resumable: false,
                task: None,
                terminal: None,
                runner: None,
                model: None,
                effort: None,
                attention_seq: None,
                attention: None,
                attention_user: false,
                can_answer_prompt: true,
                attention_target: None,
                permits: Vec::new(),
            }),
            ..StudioMenu::lot()
        }
    }

    /// The Call Sheet `Title` row's menu — switches Hollywood's own
    /// agent (`Change Hollywood's agent…`), or focuses/restarts it when
    /// configured.
    pub(crate) fn hollywood_title(cfg: Option<&backlot_stage::config::HollywoodCfg>) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::HollywoodTitle,
            role: Some(MenuRole {
                role: "hollywood".into(),
                name: "Hollywood".into(),
                state: if cfg.is_some() { "live" } else { "closed" }.into(),
                resumable: false,
                task: None,
                terminal: None,
                runner: cfg.map(|c| c.runner.clone()),
                model: cfg.map(|c| c.model.clone()),
                effort: cfg.and_then(|c| c.effort.clone()),
                attention_seq: None,
                attention: None,
                attention_user: false,
                can_answer_prompt: true,
                attention_target: None,
                permits: Vec::new(),
            }),
            ..StudioMenu::lot()
        }
    }

    /// Non-selectable header line identifying the menu's target.
    pub(crate) fn title(&self) -> String {
        let studio = self.studio.as_ref().map(|k| k.id.as_str()).unwrap_or("");
        match self.kind {
            MenuKind::Studio | MenuKind::StudioTalk(_) => format!("Studio · {studio}"),
            MenuKind::Role
            | MenuKind::Prompt
            | MenuKind::DirPrompt
            | MenuKind::Closed
            | MenuKind::Standby => {
                let name = self.role.as_ref().map(|r| r.name.as_str()).unwrap_or("");
                if studio.is_empty() {
                    format!("Role · {name}")
                } else {
                    format!("Role · {name} ({studio})")
                }
            }
            MenuKind::Task => {
                let task = self.task.as_ref().map(|t| t.id.as_str()).unwrap_or("");
                if studio.is_empty() {
                    format!("Task · {task}")
                } else {
                    format!("Task · {task} ({studio})")
                }
            }
            MenuKind::Card => match &self.card {
                Some(id) => format!("Card · {id}"),
                None => "Card".to_owned(),
            },
            MenuKind::Stage => match &self.machine {
                Some(m) => format!("Stage · {m}"),
                None => "Stage".to_owned(),
            },
            MenuKind::Lot => "Lot".to_owned(),
            MenuKind::Machine => {
                format!("Machine · {}", self.machine.as_deref().unwrap_or("Local"))
            }
            MenuKind::Hollywood(_) | MenuKind::HollywoodTitle => "Hollywood".to_owned(),
            MenuKind::Shelf => "Finished & archived".to_owned(),
        }
    }

    /// A Studio Dock `Talk(studio, seq)` row's menu — reads its
    /// `messages/…` or `reports/…` file when present, plus quick
    /// studio actions.
    pub(crate) fn studio_talk(
        key: &StudioKey,
        seq: u64,
        talk_file: Option<String>,
        offline: bool,
    ) -> StudioMenu {
        StudioMenu {
            kind: MenuKind::StudioTalk(seq),
            studio: Some(key.clone()),
            offline,
            talk_file,
            ..StudioMenu::lot()
        }
    }
}

mod items;
mod items_views;

#[cfg(test)]
#[path = "finished_tests.rs"]
mod finished_tests;
#[cfg(test)]
#[path = "tests.rs"]
mod tests;
