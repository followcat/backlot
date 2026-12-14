//! The dock's studio actions: the `o`/`p`/`s`/`f`/`+`/`-`/`y`/`d`
//! runners that build a `studio_cmds::Action` for the selected row
//! and run it through the one `ActionTracker` (S3 §3) — the only
//! keys that leave the view and write to the ledger.

use backlot_model::event::Priority;

use crate::panel::Target;
use crate::studio_cmds;

use super::App;

impl App {
    /// `o` on a closed person or a finished studio's `↺ reopen
    /// producer` line: `backlot reopen --person <role>` on the
    /// studio's machine (S2 §4, R3-N7). Anything else is a no-op —
    /// `o` is reopen-only (R3-M11).
    pub(super) fn panel_reopen_selected(&mut self) {
        let machines = self.panel_summaries();
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        let (key, role_name) = match targets.get(index).cloned() {
            Some(Target::Design(key)) => {
                self.design_read(&key);
                return;
            }
            Some(Target::Person(key, role_name)) => (key, role_name),
            // The finished studio's row (or compact finished line) names its one reopenable seat.
            Some(Target::ReopenProducer(key)) => (key, "producer".to_owned()),
            Some(Target::Block(key))
                if crate::panel::data::studio(&machines, &key)
                    .is_some_and(|s| s.studio.state == "finished" && !s.studio.ready_to_finish) =>
            {
                (key, "producer".to_owned())
            }
            _ => return,
        };
        let reopen_row = matches!(
            targets.get(index),
            Some(Target::ReopenProducer(_) | Target::Block(_))
        );
        match crate::panel::data::studio(&machines, &key)
            .and_then(|s| s.studio.roles.iter().find(|r| r.role == role_name))
        {
            Some(role) => {
                if role.state != "closed" {
                    return;
                }
                // The dock menu's rule: a resumable seat reopens, a fixed
                // seat (the producer) reopens anyway.
                let fixed = role.role == "producer" || !role.role.starts_with("actor");
                if !(role.resumable || fixed) {
                    self.show_notice(
                        "Cannot reopen",
                        &format!("{} has no saved session to resume", role.name),
                    );
                    return;
                }
            }
            // A finished studio's ledger can drop the producer row —
            // the fixed seat still reopens (`StudioMenu`'s own rule).
            None if reopen_row => {}
            None => return,
        }
        self.run_action(studio_cmds::reopen(&key, &role_name));
    }

    /// `p` on a person: the role's live screen, read-only — a
    /// user-owned prompt's peek carries the `y`/`d` answer like the
    /// Call Sheet's (D5, S2 §4).
    pub(super) fn panel_peek_selected(&mut self) {
        let machines = self.panel_summaries();
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        let Some(Target::Person(key, role_name)) = targets.get(index).cloned() else {
            return;
        };
        let Some(role) = crate::panel::data::studio(&machines, &key)
            .and_then(|s| s.studio.roles.iter().find(|r| r.role == role_name))
        else {
            return;
        };
        let Some(terminal) = role.terminal.clone() else {
            let reason = if role.state == "standby" {
                crate::studio::standby_unavailable(role)
            } else {
                "the role has no screen to peek".into()
            };
            self.show_notice("Peek unavailable", &reason);
            return;
        };
        let studio_title = self.studio_peek_title(&key, &role.name);
        self.open_peek(terminal);
        if let Some(peek) = self.peek.as_mut() {
            peek.studio_title = Some(studio_title);
            peek.prompt_advice = crate::studio::role_row::prompt_advice_full_text(role);
            if role.attention_user && role.can_answer_prompt {
                peek.prompt = Some((key.clone(), role.role.clone()));
            }
        }
    }

    /// `a` on a selected outward card or active design row in the Studio Dock.
    pub(super) fn panel_card_apply(&mut self) {
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        match targets.get(index).cloned() {
            Some(Target::OutwardCard(key, id)) => {
                self.run_action(studio_cmds::card_apply_on(key.machine, &id));
            }
            Some(Target::Design(key)) => {
                self.design_sign_confirm(&key);
            }
            _ => {}
        }
    }

    /// `r` on a selected design row (or within a studio awaiting design reply/discussion).
    pub(super) fn panel_reply_selected(&mut self) {
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        let key = match targets.get(index).cloned() {
            Some(Target::Design(key)) => Some(key),
            Some(target) => target
                .studio()
                .filter(|k| self.waiting_design(k).is_some())
                .cloned(),
            None => None,
        };
        if let Some(key) = key {
            self.design_panel_reply_or_open(&key);
        }
    }

    /// `x` on a selected outward card row in the Studio Dock.
    pub(super) fn panel_card_cancel(&mut self) {
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        if let Some(Target::OutwardCard(key, id)) = targets.get(index).cloned() {
            self.studio_dialog = Some(crate::studio_dialog::StudioDialog::reason(
                format!("Cancel card {id}"),
                false,
                crate::studio_dialog::ReasonFor::CardCancel {
                    machine: key.machine,
                    id,
                },
            ));
        }
    }

    /// `y`/`d` while the dock owns the keys: an armed finish confirm
    /// answers first — `y` runs `studio finish`, `d` stands down;
    /// on an outward card row, `y` applies and `d` cancels;
    /// otherwise the key answers a selected person's prompt. A
    /// user-owned prompt answers at once; a director-routed one
    /// asks the override confirm first (D9, S3 §2.2).
    pub(super) fn panel_decide(&mut self, allow: bool) {
        if let Some(key) = self.panel.finish_confirm.take() {
            if allow {
                self.panel_finish_run(&key);
            }
            return;
        }
        let machines = self.panel_summaries();
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        if let Some(Target::OutwardCard(key, id)) = targets.get(index).cloned() {
            if allow {
                self.run_action(studio_cmds::card_apply_on(key.machine, &id));
            } else {
                self.studio_dialog = Some(crate::studio_dialog::StudioDialog::reason(
                    format!("Cancel card {id}"),
                    false,
                    crate::studio_dialog::ReasonFor::CardCancel {
                        machine: key.machine,
                        id,
                    },
                ));
            }
            return;
        }
        let Some(Target::Person(key, role_name)) = targets.get(index).cloned() else {
            return;
        };
        let Some(role) = crate::panel::data::studio(&machines, &key)
            .and_then(|s| s.studio.roles.iter().find(|r| r.role == role_name))
            .cloned()
        else {
            return;
        };
        // A prompt on a runner that cannot answer sends nothing for the
        // key — the row's own `answer in its terminal (Enter)` says so,
        // and `y`/`d` record no decision here.
        if !role.can_answer_prompt {
            return;
        }
        if role.state == "live" && role.attention_user {
            self.approval_open_studio(
                &key,
                &role.role,
                &role.name,
                role.attention_target
                    .as_deref()
                    .or(role.attention_detail.as_deref()),
                !allow,
            );
        } else if crate::studio::is_dir_prompt(&role) {
            // D9: the prompt is routed to the director — answering it
            // myself takes the §2.2 override confirm.
            self.studio_dialog = Some(crate::studio_dialog::StudioDialog::dir_override(
                &key, &role.role, allow,
            ));
        }
    }

    /// `s` while the selected row's studio has a down stage:
    /// `backlot stage start` on that machine — the `s start` the
    /// owed-step line prints (S2 §2). Any other row is a no-op.
    pub(super) fn panel_stage_start(&mut self) {
        let machines = self.panel_summaries();
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        if let Some(Target::OutwardCard(key, id)) = targets.get(index).cloned() {
            self.run_action(studio_cmds::card_show_on(key.machine, &id));
            return;
        }
        let machine = match targets.get(index) {
            // The stage-down row's own machine (U6c) — Enter/click
            // already runs it; `s` on the row does too.
            Some(Target::Stage(machine)) => machine.clone(),
            Some(target) => {
                let Some(studio) = target
                    .studio()
                    .and_then(|key| crate::panel::data::studio(&machines, key))
                else {
                    return;
                };
                if self.machine_stage_running(studio.machine) {
                    return;
                }
                studio.machine.map(str::to_owned)
            }
            None => return,
        };
        if self.machine_stage_running(machine.as_deref()) {
            return;
        }
        if let Some(action) = self.start_action_for(machine) {
            self.run_action(action);
        }
    }

    /// `f` on a ready-to-finish studio's rows: arm the inline
    /// `finish <id>? [y/n]` line — `y` runs `studio finish`, `n` or
    /// `Esc` stands down (S2 §2's `[f]` hint made real).
    pub(super) fn panel_finish_selected(&mut self) {
        let machines = self.panel_summaries();
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        let Some(key) = targets.get(index).and_then(|t| t.studio()).cloned() else {
            return;
        };
        let ready =
            crate::panel::data::studio(&machines, &key).is_some_and(|s| s.studio.ready_to_finish);
        if ready {
            self.panel.finish_confirm = Some(key);
        }
    }

    /// The armed finish confirm's `y`: `backlot studio finish` on
    /// the studio's machine — the same command the Call Sheet's
    /// confirm runs (S1 §5).
    pub(super) fn panel_finish_run(&mut self, key: &crate::studio::StudioKey) {
        self.run_action(studio_cmds::finish(key, None));
    }

    /// `+`/`-` on a selected actor or task row: raise/lower the
    /// task's priority (`backlot priority --task … --as user`, S2
    /// §4). Clamped at the ends — no action is spawned there.
    pub(super) fn panel_priority(&mut self, delta: i32) {
        let machines = self.panel_summaries();
        let targets = self.panel_targets();
        let index = self.panel_selected_index(&targets);
        // (studio, task id, current level): a person's own task, or
        // the task row's task itself.
        let Some((key, task, priority)) = (match targets.get(index).cloned() {
            Some(Target::Person(key, role_name)) => crate::panel::data::studio(&machines, &key)
                .and_then(|s| {
                    s.studio
                        .roles
                        .iter()
                        .find(|r| r.role == role_name)
                        .map(|r| (key.clone(), r.task.clone(), r.priority))
                }),
            Some(Target::Task(key, id)) => {
                crate::panel::data::studio(&machines, &key).and_then(|s| {
                    s.studio
                        .tasks
                        .iter()
                        .find(|t| t.id == id)
                        .map(|t| (key.clone(), Some(t.id.clone()), Some(t.priority)))
                })
            }
            _ => None,
        }) else {
            return;
        };
        let (Some(task), Some(priority)) = (task, priority) else {
            return; // only actors/tasks carry a task priority
        };
        let next = match (delta > 0, priority) {
            (true, Priority::Low) => Some(Priority::Normal),
            (true, Priority::Normal) => Some(Priority::High),
            (false, Priority::High) => Some(Priority::Normal),
            (false, Priority::Normal) => Some(Priority::Low),
            _ => None,
        };
        let Some(next) = next else { return };
        self.run_action(studio_cmds::priority(&key, &task, &next.to_string()));
    }
}
