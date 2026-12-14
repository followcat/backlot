//! The Call Sheet's row actions (S1 §5, S3 §3): each key's
//! `studio_cmds::Action` on the right machine — a remote studio's
//! prompt, stage and finish actions go through `RemoteRunner` by
//! the tracker's `machine`; cards and `tell` stay on the local core.
//! Pending, toast and failure all ride the one `ActionTracker`.

use super::App;
use crate::hollywood::{Confirm, Target};
use crate::studio::StudioKey;
use crate::studio_cmds;

impl App {
    /// `y`/`d` on a prompt row: a user-owned prompt answers `backlot
    /// approve` at once; a director-routed one takes the D9 override
    /// confirm first (§2.2).
    pub(crate) fn hollywood_prompt_decision(
        &mut self,
        studio: &StudioKey,
        role: &str,
        allow: bool,
    ) {
        let machines = self.panel_summaries();
        let found = crate::panel::data::studio(&machines, studio)
            .and_then(|s| s.studio.roles.iter().find(|r| r.role == role));
        let Some(r) = found else {
            self.show_notice(
                "Prompt already cleared",
                &format!("{role} has no open prompt"),
            );
            return;
        };
        // A runner that cannot answer sends nothing: the key records no
        // decision and the row already says to answer in the terminal.
        if !r.can_answer_prompt {
            return;
        }
        let user_prompt = r.state == "live"
            && (r.attention_user
                || (crate::studio::glyphs::Person::of(r)
                    == crate::studio::glyphs::Person::UserPrompt
                    && r.attention_seq.is_some()));
        if user_prompt {
            let detail = r
                .attention_target
                .as_deref()
                .or(r.attention_detail.as_deref());
            self.approval_open_studio(studio, role, &r.name, detail, !allow);
        } else if crate::studio::is_dir_prompt(r) {
            self.studio_dialog = Some(crate::studio_dialog::StudioDialog::dir_override(
                studio, role, allow,
            ));
        } else {
            self.show_notice(
                "Prompt already cleared",
                &format!("{} has no open prompt", r.name),
            );
        }
    }

    /// Whether Hollywood's live row owns a prompt — the only state
    /// its `y`/`d` answer.
    fn hollywood_asking(&self) -> bool {
        let machines = self.panel_summaries();
        let hw = crate::hollywood::local_summary(&machines).and_then(|s| s.hollywood.as_ref());
        if hw.is_some_and(|h| crate::hollywood::handoff_phase(h) == Some("needs_approval")) {
            return true;
        }
        crate::hollywood::hollywood_asking(&machines)
    }

    pub(crate) fn hollywood_handoff_active(&self) -> bool {
        let machines = self.panel_summaries();
        crate::hollywood::local_summary(&machines)
            .and_then(|s| s.hollywood.as_ref())
            .is_some_and(crate::hollywood::is_handoff_active)
    }

    pub(crate) fn hw_switch_prefer_alternative(&self) -> bool {
        let machines = self.panel_summaries();
        crate::hollywood::local_summary(&machines)
            .and_then(|s| s.hollywood.as_ref())
            .is_some_and(|h| {
                crate::hollywood::is_quota_or_error(h)
                    || crate::hollywood::handoff_phase(h) == Some("rolled_back")
                    || (!h.attention_user && h.work == Some(backlot_model::summary::Work::Blocked))
            })
    }

    /// `p` on the live row: during verifying/needs_approval handoff peeks the
    /// candidate terminal (`peek next p`); otherwise peeks active Hollywood.
    fn hollywood_peek_live(&mut self) {
        let addr = if self.hollywood_handoff_active() {
            self.candidate_hollywood_terminal()
                .or_else(|| self.hollywood_terminal())
        } else {
            self.hollywood_terminal()
        };
        match addr {
            Some(terminal) => self.open_peek(terminal),
            None => self.show_notice(
                "Hollywood",
                "bl-hollywood is not running — the stage starts it",
            ),
        }
    }

    /// `p` on a prompt row or a frame's on-set role: the role's live
    /// screen, read-only — machine-qualified for a remote studio. The
    /// peek carries the prompt only while the role actually owns one:
    /// an unprompted seat would otherwise answer `y`/`d` into thin
    /// air.
    fn hollywood_peek(&mut self, studio: &StudioKey, role: &str) {
        let machines = self.panel_summaries();
        let found = crate::panel::data::studio(&machines, studio).and_then(|s| {
            s.studio.roles.iter().find(|r| r.role == role).map(|r| {
                (
                    r.terminal.clone(),
                    r.attention_user && r.can_answer_prompt,
                    r.name.clone(),
                )
            })
        });
        match found {
            Some((Some(terminal), attention_user, role_name)) => {
                let studio_title = self.studio_peek_title(studio, &role_name);
                self.open_peek(terminal);
                if let Some(peek) = self.peek.as_mut() {
                    peek.studio_title = Some(studio_title);
                    peek.prompt = attention_user.then(|| (studio.clone(), role.to_string()));
                }
            }
            Some((None, _, _)) | None => {
                self.show_notice("Hollywood", "the role has no screen to peek")
            }
        }
    }

    /// `p` on a studio frame or its READY row: the role the frame
    /// already calls "on set" — the live worker, else the producer.
    /// When that seat owns a user prompt the peek carries it like the
    /// prompt row's does.
    fn hollywood_peek_on_set(&mut self, studio: &StudioKey) {
        let machines = self.panel_summaries();
        let role = crate::panel::data::studio(&machines, studio)
            .and_then(|s| crate::hollywood::on_set(s.studio).map(|r| r.role.clone()));
        match role {
            Some(role) => self.hollywood_peek(studio, &role),
            None => self.show_notice("Hollywood", "the studio has no one on set to peek"),
        }
    }

    /// `s` on a stage row or a stopped-stage frame: `backlot stage
    /// start` on the machine — the same command the panel's `s` runs.
    pub(super) fn hollywood_stage_start(&mut self, machine: Option<String>) {
        if let Some(action) = self.start_action_for(machine) {
            self.run_action(action);
        }
    }

    /// Whether the studio `key` names is `ready_to_finish` — the one
    /// state a frame's `f` arms the finish confirm on. A document that
    /// no longer lists it (a publish raced the press) reads not ready.
    fn hollywood_studio_ready(&self, key: &StudioKey) -> bool {
        let machines = self.panel_summaries();
        crate::panel::data::studio(&machines, key).is_some_and(|s| s.studio.ready_to_finish)
    }

    /// `f` on a ready row: `backlot studio finish`, on the studio's
    /// own machine, after the inline confirm answers `y`.
    fn hollywood_finish(&mut self, key: &StudioKey) {
        self.run_action(studio_cmds::finish(key, None));
    }

    /// `q` on a READY row: `backlot studio hold`, on the studio's own
    /// machine, with no confirm — READY returns when new work arrives.
    fn hollywood_hold(&mut self, key: &StudioKey) {
        self.run_action(studio_cmds::hold(key));
        self.show_notice(
            &format!("Held {}", key.id),
            "READY comes back when the studio gets new work.",
        );
    }

    fn card_machine(&self, id: &str) -> Option<String> {
        if let Some(crate::hollywood::Target::OutwardCard(key, cid)) =
            self.hollywood.selected.as_ref()
            && self.hollywood.expanded()
            && cid == id
        {
            return key.machine.clone();
        }
        if let Some(crate::panel::Target::OutwardCard(key, cid)) = self.panel.selected.as_ref()
            && cid == id
        {
            return key.machine.clone();
        }
        let machines = self.panel_summaries();
        if crate::hollywood::local_summary(&machines)
            .and_then(|s| s.hollywood.as_ref())
            .is_some_and(|h| h.cards.iter().any(|c| c.id == id))
        {
            return None;
        }
        machines
            .iter()
            .find(|m| {
                m.summary
                    .studios
                    .iter()
                    .any(|s| s.outward_cards.iter().any(|c| c.id == id))
            })
            .and_then(|m| m.machine.clone())
    }

    pub(super) fn hollywood_card_apply_on(&mut self, machine: Option<String>, id: &str) {
        self.run_action(studio_cmds::card_apply_on(machine, id));
    }

    pub(super) fn hollywood_card_cancel_on(&mut self, machine: Option<String>, id: &str) {
        self.studio_dialog = Some(crate::studio_dialog::StudioDialog::reason(
            format!("Cancel card {id}"),
            false,
            crate::studio_dialog::ReasonFor::CardCancel {
                machine,
                id: id.to_owned(),
            },
        ));
    }

    pub(super) fn hollywood_card_show_on(&mut self, machine: Option<String>, id: &str) {
        self.run_action(studio_cmds::card_show_on(machine, id));
    }

    /// `a` / Apply on the selected card: `backlot card apply <id>`.
    pub(super) fn hollywood_card_apply(&mut self, id: &str) {
        let machine = self.card_machine(id);
        self.hollywood_card_apply_on(machine, id);
    }

    /// `x` / Cancel on the selected card: the reason dialog asks
    /// first (§2.1 — a card cancel's reason is optional).
    pub(super) fn hollywood_card_cancel(&mut self, id: &str) {
        let machine = self.card_machine(id);
        self.hollywood_card_cancel_on(machine, id);
    }

    /// A plain key on the selected row — the Call Sheet's own
    /// dispatch (S1 §5). Returns true when the key was the row's;
    /// the footer's slot mask is tested against this answer.
    pub(crate) fn hollywood_row_key(&mut self, code: crossterm::event::KeyCode) -> bool {
        use crossterm::event::KeyCode;
        let targets = self.hollywood_targets();
        let index = self.hollywood_selected_index(&targets);
        match (targets.get(index).cloned(), code) {
            (Some(Target::Prompt(studio, role)), KeyCode::Char('y')) => {
                self.hollywood_prompt_decision(&studio, &role, true);
            }
            (Some(Target::Prompt(studio, role)), KeyCode::Char('d')) => {
                self.hollywood_prompt_decision(&studio, &role, false);
            }
            (Some(Target::Prompt(studio, role)), KeyCode::Char('p')) => {
                self.hollywood_peek(&studio, &role);
            }
            // The live row answers only while Hollywood's own prompt
            // stands: the same `approve` a role's prompt sends, on
            // Hollywood's ledger, and option 1's run-once allow. The
            // needs-you list's HOLLYWOOD row shares this target.
            (Some(Target::Hollywood | Target::HollywoodLive), KeyCode::Char('y'))
                if self.hollywood_asking() =>
            {
                let detail =
                    crate::hollywood::local_summary(&self.panel_summaries()).and_then(|s| {
                        s.hollywood.as_ref().and_then(|h| {
                            h.attention_target
                                .clone()
                                .or_else(|| h.attention_detail.clone())
                        })
                    });
                self.approval_open_hollywood(detail.as_deref(), false);
            }
            (Some(Target::Hollywood | Target::HollywoodLive), KeyCode::Char('d'))
                if self.hollywood_asking() =>
            {
                let detail =
                    crate::hollywood::local_summary(&self.panel_summaries()).and_then(|s| {
                        s.hollywood.as_ref().and_then(|h| {
                            h.attention_target
                                .clone()
                                .or_else(|| h.attention_detail.clone())
                        })
                    });
                self.approval_open_hollywood(detail.as_deref(), true);
            }
            (Some(Target::HollywoodQuestion), KeyCode::Char('p')) => self.hollywood_peek_live(),
            (Some(Target::Hollywood | Target::HollywoodLive), KeyCode::Char('p')) => {
                self.hollywood_peek_live()
            }
            (
                Some(Target::Title | Target::Hollywood | Target::HollywoodLive),
                KeyCode::Char('w'),
            ) => {
                self.hw_switch_open(self.hw_switch_prefer_alternative());
            }
            (
                Some(Target::Title | Target::Hollywood | Target::HollywoodLive),
                KeyCode::Char('x'),
            ) if self.hollywood_handoff_active() => {
                self.run_action(studio_cmds::hollywood_switch_cancel());
            }
            // A role's needs-you or asks row peeks the role itself; a
            // no-requirement studio peeks its producer.
            (Some(Target::Role(studio, role)), KeyCode::Char('p')) => {
                self.hollywood_peek(&studio, &role);
            }
            (Some(Target::Role(studio, role)), KeyCode::Char('r'))
                if self.ask_target(&studio, &role).is_some() =>
            {
                self.hollywood_reply(&studio, &role, crate::hollywood::ReplyTargetKind::Ask);
            }
            (Some(Target::Role(studio, role)), KeyCode::Char('x')) => {
                self.hollywood_role_x(&studio, &role);
            }
            (Some(Target::Tell(key)), KeyCode::Char('p')) => {
                self.hollywood_peek(&key, "producer");
            }
            // A studio frame's `p`: peek the role on set — the live
            // worker the frame already names, else the producer. The
            // footer's `p peek` is no longer dead weight off prompt
            // rows. The READY row is `f`/`↵` only (S1 §4) — peek stays
            // on its frame.
            (Some(Target::Studio(key)), KeyCode::Char('p')) => {
                self.hollywood_peek_on_set(&key);
            }
            (Some(Target::Stage(machine, false)), KeyCode::Char('s')) => {
                self.hollywood_stage_start(machine);
            }
            // `s` on a studio frame whose machine's stage is down
            // starts it — the same offer the STAGE STOPPED row and
            // the frame's own state line make. The guard is the row's
            // own rule: an unreachable machine stays a check, not a
            // start.
            (Some(Target::Studio(key)), KeyCode::Char('s'))
                if crate::hollywood::conn_of(&self.view, key.machine.as_deref())
                    != crate::hollywood::Conn::Offline
                    && !self.machine_stage_running(key.machine.as_deref()) =>
            {
                self.hollywood_stage_start(key.machine.clone());
            }
            (Some(Target::Card(id)), KeyCode::Char('a')) => self.hollywood_card_apply(&id),
            (Some(Target::Card(id)), KeyCode::Char('x')) => self.hollywood_card_cancel(&id),
            (Some(Target::OutwardCard(key, id)), KeyCode::Char('a' | 'y')) => {
                self.hollywood_card_apply_on(key.machine, &id);
            }
            (Some(Target::OutwardCard(key, id)), KeyCode::Char('x' | 'd')) => {
                self.hollywood_card_cancel_on(key.machine, &id);
            }
            (Some(Target::OutwardCard(key, id)), KeyCode::Char('s')) => {
                self.hollywood_card_show_on(key.machine, &id);
            }
            // `s` is stage-start only (R3-M11) — a card's read is
            // `⏎`, so no card arm names `s` anymore.
            (Some(Target::Ready(key)), KeyCode::Char('f')) => {
                self.hollywood.confirm = Some(Confirm::Finish(key));
            }
            (Some(Target::Ready(key)), KeyCode::Char('q')) => {
                self.hollywood_hold(&key);
            }
            (Some(Target::Decision(key)), KeyCode::Char('o')) => {
                self.design_read(&key);
            }
            (Some(Target::Decision(key)), KeyCode::Char('r')) => {
                self.design_sheet_reply_or_open(&key);
            }
            (Some(Target::Decision(key)), KeyCode::Char('a')) => {
                self.design_sign_confirm(&key);
            }
            // A studio frame's `f`: arm the same finish the READY row
            // arms, but only on the studio that is `ready_to_finish`.
            // A frame and its READY row are one studio, so the chips
            // and the frame answer alike; a finished chip, an
            // open-task studio and the new-studio frame stay no-ops —
            // the guard keeps them reading false, the way the footer
            // never names a press it would leave inert.
            (Some(Target::Studio(key)), KeyCode::Char('f'))
                if self.hollywood_studio_ready(&key) =>
            {
                let band = self.hollywood_nav_band();
                if let Some(idx) = band.iter().position(|t| t == &Target::Ready(key.clone())) {
                    self.hollywood_reveal_card(&band, idx);
                }
                self.hollywood.confirm = Some(Confirm::Finish(key));
            }
            _ => return false,
        }
        true
    }

    /// The armed `y/n` confirm's answer — `y` runs the action, `n`
    /// and `Esc` stand down. True when one was armed.
    pub(super) fn hollywood_confirm_key(&mut self, code: crossterm::event::KeyCode) -> bool {
        use crossterm::event::KeyCode;
        let Some(confirm) = self.hollywood.confirm.clone() else {
            return false;
        };
        match code {
            KeyCode::Char('y') => {
                self.hollywood.confirm = None;
                match confirm {
                    Confirm::Finish(key) => self.hollywood_finish(&key),
                }
            }
            KeyCode::Char('n') | KeyCode::Esc => {
                self.hollywood.confirm = None;
            }
            _ => {}
        }
        true
    }

    /// Enter on the composing `›` line: a nonempty line goes out as
    /// `backlot tell hollywood "<line>"` (D20) and the line stays in
    /// `Compose` for the next message (R3-2's Call Sheet rule — the
    /// dock's Enter rests instead); an empty Enter sends nothing and
    /// lets the line rest.
    pub(super) fn hollywood_input_submit(&mut self) {
        let line = self.hollywood.input.as_str().trim().to_string();
        if line.is_empty() {
            self.hollywood.editing = false;
            self.hollywood.history.reset_nav();
            return;
        }
        self.sync_hollywood_reply_target();
        self.sync_hollywood_history();
        self.hollywood.history.record_send(&line);
        self.hollywood.input.clear();
        let reply = self.hollywood.reply_to.take();
        self.hollywood.clear_reply();
        if let Some((studio, role)) = reply {
            let seq = self.hollywood.next_reply_echo_seq;
            self.hollywood.next_reply_echo_seq =
                self.hollywood.next_reply_echo_seq.saturating_add(1);
            self.hollywood
                .reply_echoes
                .push(backlot_model::summary::Exchange {
                    seq,
                    who: "user".into(),
                    to: Some(format!("{} · {}", studio.id, role)),
                    kind: Some("callsheet-reply".into()),
                    card_state: None,
                    task: None,
                    about: None,
                    ts_ms: Some(crate::update_state::now_ms()),
                    text: line.clone(),
                    has_body: false,
                    ask: false,
                });
            if self.hollywood.reply_echoes.len() > crate::hollywood::MAX_TALK_ENTRIES {
                self.hollywood.reply_echoes.remove(0);
            }
            self.run_action(studio_cmds::tell(&studio, &role, &line));
        } else {
            let about = self.hollywood_about_target();
            self.run_action(studio_cmds::tell_hollywood(&line, about.as_ref()));
        }
    }
}
