//! The row model's fit half: how tall each block is, which blocks
//! earn an expanded slot inside the body's height, the studio's
//! mark counts and the strip's never-blank role pick. Pure
//! projections over `StudioSummary` + `Panel` — `rows.rs` assembles
//! what these decide.

use backlot_model::state::TaskStatus;
use backlot_model::summary::{RoleSummary, StudioSummary, TaskSummary};

use super::Panel;
use super::data::StudioRef;
use super::draw_compact::is_active_or_alert_role;
use super::rows::*;
use super::rows_fold::{BlockState, accepted_fold_ids, folded_block_height, selected_studio};
use crate::studio::StudioKey;
use crate::studio::glyphs::Person;

/// The order a stacked block's mark counts follow — the urgents
/// first, then the working and quiet states.
const MARK_ORDER: [Person; 13] = [
    Person::UserPrompt,
    Person::DirPrompt,
    Person::NeedsYou,
    Person::Asks,
    Person::Stuck,
    Person::Failed,
    Person::Lost,
    Person::Working,
    Person::Slot,
    Person::Idle,
    Person::Ready,
    Person::Resumable,
    Person::Closed,
];

/// A stacked block's mark counts — `(mark, n)` for each nonzero mark
/// in `MARK_ORDER`.
pub(crate) fn mark_counts(studio: &StudioSummary) -> Vec<(Person, usize)> {
    MARK_ORDER
        .into_iter()
        .filter_map(|mark| {
            let n = studio
                .roles
                .iter()
                .filter(|role| Person::of(role) == mark)
                .count();
            (n > 0).then_some((mark, n))
        })
        .collect()
}

/// The health one studio's rows share — the block header's glyph
/// and the strip line's mark compute it the same way.
pub(crate) fn health_of(
    studio: &StudioSummary,
    stage: bool,
    reachable: bool,
) -> crate::studio::glyphs::Health {
    use crate::studio::glyphs::Health;
    if !reachable || studio.error.is_some() {
        Health::Offline
    } else if !stage {
        Health::StageDown
    } else if studio.ready_to_finish || studio.state == "finished" {
        Health::Ready
    } else {
        Health::Live
    }
}

/// The role groups a block separates with a thin rule, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoleGroup {
    Producer,
    Director,
    Writer,
    Actors,
}

impl RoleGroup {
    fn index(self) -> usize {
        match self {
            RoleGroup::Producer => 0,
            RoleGroup::Director => 1,
            RoleGroup::Writer => 2,
            RoleGroup::Actors => 3,
        }
    }
}

/// A role key's group — fixed seats by name, every `actor…` together.
pub(super) fn role_group(role: &str) -> RoleGroup {
    match role {
        "producer" => RoleGroup::Producer,
        "director" => RoleGroup::Director,
        "writer" => RoleGroup::Writer,
        _ => RoleGroup::Actors,
    }
}

/// How many thin rules a block draws across a specific role list.
pub(super) fn divider_count_for(roles: &[&RoleSummary]) -> usize {
    let mut seen = [false; 4];
    for role in roles {
        seen[role_group(&role.role).index()] = true;
    }
    seen.iter()
        .filter(|present| **present)
        .count()
        .saturating_sub(1)
}

/// How many thin rules a block draws: one between each pair of
/// adjacent non-empty role groups, so an empty group leaves no rule.
#[allow(dead_code)]
pub(super) fn divider_count(studio: &StudioSummary) -> usize {
    divider_count_for(&live_roles(studio))
}

/// The studio's non-closed roles in display order: `producer`,
/// `director`, `writer` first when present, then the actors in the
/// summary's order. Closed roles come after (S2 §2).
pub(crate) fn live_roles(studio: &StudioSummary) -> Vec<&RoleSummary> {
    let mut out: Vec<&RoleSummary> = Vec::new();
    for fixed in backlot_model::roles::FIXED_ROLES.iter().copied() {
        out.extend(
            studio
                .roles
                .iter()
                .filter(|r| r.role == fixed && r.state != "closed"),
        );
    }
    out.extend(
        studio
            .roles
            .iter()
            .filter(|r| r.state != "closed" && !backlot_model::roles::is_fixed(r.role.as_str())),
    );
    out
}

/// The studio's closed roles — under the closed fold line (S2 §2).
pub(super) fn closed_roles(studio: &StudioSummary) -> impl Iterator<Item = &RoleSummary> {
    studio.roles.iter().filter(|r| r.state == "closed")
}

/// Whether a live (non-closed) role's row already represents `task`.
pub(super) fn represented(studio: &StudioSummary, task: &TaskSummary) -> bool {
    if task.status == TaskStatus::PendingSupervision {
        return false;
    }
    studio
        .roles
        .iter()
        .any(|r| r.state != "closed" && (r.task.as_deref() == Some(task.id.as_str())))
}

/// The dock's task rows: tasks with no live actor row, minus the
/// terminal states that never draw (`abandoned`, `taken_over`) and,
/// while the done fold is shut, `accepted`/`partially_accepted`.
/// Ledger order is the summary's order.
pub(super) fn task_rows(
    studio: &StudioSummary,
    accepted_open: bool,
) -> impl Iterator<Item = &TaskSummary> {
    let fold = fold_count(studio) >= 2 && !accepted_open;
    studio.tasks.iter().filter(move |t| {
        if matches!(t.status, TaskStatus::Abandoned | TaskStatus::TakenOver)
            || represented(studio, t)
        {
            return false;
        }
        if fold
            && matches!(
                t.status,
                TaskStatus::Accepted | TaskStatus::PartiallyAccepted
            )
        {
            return false;
        }
        true
    })
}

/// The number of accepted tasks behind the fold — the `✓ <n>`
/// line's count; `0` means no fold line at all.
pub(super) fn fold_count(studio: &StudioSummary) -> usize {
    accepted_fold_ids(studio).len()
}

/// A person's line count: itself plus an open `Space` drawer.
pub(super) fn person_height(studio: StudioRef<'_>, role: &RoleSummary, panel: &Panel) -> usize {
    let mut height = 1;
    if panel
        .drawer
        .as_ref()
        .is_some_and(|d| *d == Target::Person(studio.key(), role.role.clone()))
    {
        height += super::row_lines::person_drawer(studio, role).len();
    }
    height
}

/// The task section's line count: task rows plus the fold line and
/// any open drawer under a task row.
pub(super) fn tasks_height(studio: StudioRef<'_>, panel: &Panel, accepted_open: bool) -> usize {
    let mut height = task_rows(studio.studio, accepted_open)
        .map(|t| {
            1 + usize::from(
                panel
                    .drawer
                    .as_ref()
                    .is_some_and(|d| *d == Target::Task(studio.key(), t.id.clone())),
            ) * 3
        })
        .sum::<usize>();
    height += usize::from(fold_count(studio.studio) >= 2);
    height
}

/// The closed section's line count: the `□ <n> closed` fold row when
/// any closed role exists, plus each closed role when open.
pub(super) fn closed_height(studio: StudioRef<'_>, panel: &Panel, closed_open: bool) -> usize {
    if closed_roles(studio.studio).next().is_none() {
        return 0;
    }
    let mut height = 1;
    if closed_open {
        for role in closed_roles(studio.studio) {
            height += person_height(studio, role, panel);
        }
    }
    height
}

/// Rendered row count for a studio's `›` input line (1 while empty, wrapped rows up to cap otherwise).
pub(super) fn input_row_height(
    studio: StudioRef<'_>,
    panel: &Panel,
    body_width: u16,
    body_height: u16,
) -> u16 {
    let Some(draft) = panel.draft(&studio.key()) else {
        return 1;
    };
    if draft.as_str().is_empty() {
        return 1;
    }
    let text_w = super::draw_blocks::input_text_width(body_width, None).max(1);
    let max_rows = if body_height == 0 {
        crate::chrome::text_editor_wrap::INPUT_MAX_ROWS
    } else {
        crate::chrome::text_editor_wrap::input_max_rows(body_height)
    };
    draft.wrapped_row_count(text_w, max_rows)
}

/// An expanded block's height without talk rows or the selected
/// entry's expansion: top + bottom borders, compose divider + `›` (or
/// reopen line), owed/report/confirm/next/usage lines, live people,
/// role dividers, task section, and closed section.
#[cfg(test)]
pub(super) fn block_height(
    studio: StudioRef<'_>,
    panel: &Panel,
    owed: bool,
    accepted_open: bool,
    closed_open: bool,
) -> usize {
    block_height_with_width(
        studio,
        panel,
        owed,
        accepted_open,
        closed_open,
        super::rows::DEFAULT_BODY_WIDTH,
        24,
    )
}

/// Width/height-aware variant of [`block_height`] accounting for wrapped `›` input lines.
pub(super) fn block_height_with_width(
    studio: StudioRef<'_>,
    panel: &Panel,
    owed: bool,
    accepted_open: bool,
    closed_open: bool,
    body_width: u16,
    body_height: u16,
) -> usize {
    let has_input_divider = !(studio.studio.state == "finished" && !studio.studio.ready_to_finish);
    let input_extra = if has_input_divider {
        usize::from(input_row_height(studio, panel, body_width, body_height).saturating_sub(1))
    } else {
        0
    };
    let report_pending = !studio.studio.needs_upgrade && super::data::report_pending(studio.studio);
    let finish_confirm =
        !studio.studio.needs_upgrade && panel.finish_confirm.as_ref() == Some(&studio.key());
    let next_step = !studio.studio.needs_upgrade && super::data::next_step(studio.studio).is_some();
    let mut height = 3
        + usize::from(has_input_divider)
        + input_extra
        + usize::from(owed)
        + usize::from(report_pending)
        + usize::from(finish_confirm)
        + usize::from(next_step)
        + usize::from(studio.studio.usage.is_some())
        + super::draw_design::block_line_count(studio.studio)
        + studio.studio.outward_cards.len();
    let shown = live_roles(studio.studio);
    for role in &shown {
        height += person_height(studio, role, panel);
    }
    height += divider_count_for(&shown);
    height += tasks_height(studio, panel, accepted_open);
    height += closed_height(studio, panel, closed_open);
    height
}

/// The selected block's talk plan: how many newest turns it may draw,
/// and how many rows the selected entry's expansion may take from what
/// the talk lines leave.
#[derive(Debug, Default)]
pub(super) struct TalkPlan {
    pub budgets: std::collections::BTreeMap<StudioKey, usize>,
    pub selected: Option<StudioKey>,
    pub expansion_cap: usize,
}

/// How many newest `exchange` lines the selected full block may render
/// under `body_height` without starving roles, tasks, folded blocks,
/// or the `›` input line. A selected talk line always stays among them;
/// the expansion takes only the rows left over.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn talk_budgets(
    studios: &[StudioRef<'_>],
    states: &std::collections::BTreeMap<StudioKey, BlockState>,
    panel: &Panel,
    current: Option<&StudioKey>,
    body_height: u16,
    header_rows: usize,
    ctx: &dyn Fn(StudioRef<'_>) -> bool,
) -> TalkPlan {
    talk_budgets_with_width(
        studios,
        states,
        panel,
        current,
        body_height,
        super::rows::DEFAULT_BODY_WIDTH,
        header_rows,
        ctx,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn talk_budgets_with_width(
    studios: &[StudioRef<'_>],
    states: &std::collections::BTreeMap<StudioKey, BlockState>,
    panel: &Panel,
    current: Option<&StudioKey>,
    body_height: u16,
    body_width: u16,
    header_rows: usize,
    ctx: &dyn Fn(StudioRef<'_>) -> bool,
) -> TalkPlan {
    let mut plan = TalkPlan::default();
    let Some(sel_key) = selected_studio(studios, panel, current) else {
        return plan;
    };
    let Some(target) = studios.iter().copied().find(|s| {
        s.key() == sel_key
            && states.get(&sel_key) == Some(&BlockState::Full)
            && !s.studio.exchange.is_empty()
    }) else {
        return plan;
    };
    plan.selected = Some(sel_key.clone());
    let ex = &target.studio.exchange;
    // A trailing coach turn never settles the reply cue.
    let show_status = super::rows::last_reply_line(ex).is_some_and(|l| l.who == "user");
    let desired = ex.len() + usize::from(show_status);
    if body_height == 0 {
        plan.budgets.insert(sel_key, desired);
        return plan;
    }
    let used = header_rows
        + usize::from(panel.hollywood_hint)
        + usize::from(panel.update.is_some())
        + studios
            .iter()
            .map(|studio| {
                let key = studio.key();
                match states.get(&key).copied().unwrap_or(BlockState::Stacked) {
                    BlockState::Full => block_height_with_width(
                        *studio,
                        panel,
                        ctx(*studio),
                        panel.accepted_open(&key),
                        panel.closed_open(&key),
                        body_width,
                        body_height,
                    ),
                    BlockState::Folded => folded_block_height(studio.studio),
                    BlockState::Compact(_) => {
                        1 + usize::from(panel.finish_confirm.as_ref() == Some(&key))
                    }
                    BlockState::Stacked => 1,
                }
            })
            .sum::<usize>();
    let avail = body_height as usize;
    // A selected talk line is never allowed to fall out of the drawn
    // budget: cover newest down to it. The status line takes its own
    // slot, so a >= 2-turn selection pays one more.
    let required = match panel.selected.as_ref() {
        Some(Target::Talk(selected, seq)) if *selected == sel_key => {
            ex.iter().position(|line| line.seq == *seq).map(|idx| {
                let needed = ex.len() - idx;
                needed + usize::from(show_status && needed >= 2)
            })
        }
        _ => None,
    };
    let mut budget = if used > avail {
        // When non-chat rows exceed a normal-height dock, keep at most
        // the newest 2 turns on the selected studio (`0` at `<= 10`).
        if avail > 10 { ex.len().min(2) } else { 0 }
    } else {
        let slack = avail - used;
        // With a talk line selected, keep one row for its expansion so
        // its cut marker (and `… +N older`) can show.
        match required {
            Some(required) if slack > required => desired.min(slack - 1).max(required),
            _ => slack.min(desired),
        }
    };
    if let Some(required) = required {
        budget = budget.max(required);
    }
    plan.budgets.insert(sel_key, budget);
    plan.expansion_cap = if used > avail {
        0
    } else {
        (avail - used)
            .saturating_sub(budget)
            .min(super::talk_expand::TALK_CAP)
    };
    plan
}

/// The collapsed strip's role lines: live roles that are working or
/// demand attention (prompt/asks/needs/stuck/failed/lost/queued).
pub(super) fn strip_roles(studio: &StudioSummary) -> Vec<&RoleSummary> {
    studio
        .roles
        .iter()
        .filter(|r| r.state != "closed" && is_active_or_alert_role(r))
        .collect()
}
