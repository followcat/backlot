//! The waiting row's text model: each item's glyph, head text,
//! action chips and detail line — kept apart from the band's
//! painter so the words and the cells change independently.

use super::rows::Live;
use super::sheet::{PromptItem, ReadyItem, RoleItem, StageItem, StudioItem, Wait, machine_label};

/// The four Call Sheet urgency buckets surfaced by the Lot Pill (`S3 §4.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitBucket {
    /// Permission prompt, blocked/needs-you role, user-prompting Hollywood, or down/offline stage.
    Blocking,
    /// Open role question, non-blocking Hollywood wait, or studio awaiting initial direction.
    Asks,
    /// Open Hollywood or outward push/PR action card.
    Cards,
    /// Finish-ready studio awaiting wrap-up confirmation.
    Ready,
}

impl WaitBucket {
    pub(crate) fn of(wait: &Wait<'_>) -> Self {
        match wait {
            Wait::HollywoodQuestion(_) => Self::Asks,
            Wait::Prompt(_) | Wait::Stage(_) | Wait::Upgrade(_) | Wait::Halted(_) => Self::Blocking,
            Wait::Role(item) => {
                if item.asks {
                    Self::Asks
                } else {
                    Self::Blocking
                }
            }
            Wait::Hollywood(hollywood) => {
                if hollywood.attention_user {
                    Self::Blocking
                } else {
                    Self::Asks
                }
            }
            Wait::Decision(_) | Wait::NoRequirement(_) => Self::Asks,
            Wait::Card(_) | Wait::Outward(_) => Self::Cards,
            Wait::Ready(_) => Self::Ready,
        }
    }
}

/// One action chip's label and its key — resting ` a apply `, focused `‹ a apply ›`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chip {
    pub label: &'static str,
    pub key: &'static str,
    /// The row's primary action — lit `accent` on the selected row.
    pub primary: bool,
}

/// A chip's text at full/compact widths and focused/resting states:
/// focused `‹ y allow ›` (`‹y›` compact), resting ` y allow ` (`y` compact).
pub(crate) fn chip_text(chip: &Chip, compact: bool, focused: bool) -> String {
    match (compact, focused) {
        (true, true) => format!("‹{}›", chip.key),
        (true, false) => chip.key.to_string(),
        (false, true) => format!("‹ {} {} ›", chip.key, chip.label),
        (false, false) => format!(" {} {} ", chip.key, chip.label),
    }
}

/// The waiting row's chips: focused `‹ k label ›` / `‹k›`, resting ` k label ` / `k`.
pub(crate) fn chips_of(wait: &Wait<'_>) -> Vec<Chip> {
    match wait {
        // A prompt row only promises the keys that work: a runner with
        // no approval key offers peek and Enter, never `allow y`.
        Wait::Prompt(_) if !wait.can_answer() => vec![
            Chip {
                label: "peek",
                key: "p",
                primary: true,
            },
            Chip {
                label: "open",
                key: "↵",
                primary: false,
            },
        ],
        Wait::Prompt(_) => vec![
            Chip {
                label: "allow",
                key: "y",
                primary: true,
            },
            Chip {
                label: "deny",
                key: "d",
                primary: false,
            },
            Chip {
                label: "peek",
                key: "p",
                primary: false,
            },
            Chip {
                label: "open",
                key: "↵",
                primary: false,
            },
        ],
        Wait::Role(item) if item.asks => vec![
            Chip {
                label: "reply",
                key: "r",
                primary: true,
            },
            Chip {
                label: "mark read",
                key: "x",
                primary: false,
            },
            Chip {
                label: "peek",
                key: "p",
                primary: false,
            },
            Chip {
                label: "read it",
                key: "↵",
                primary: false,
            },
        ],
        Wait::HollywoodQuestion(_) => vec![
            Chip {
                label: "open",
                key: "↵",
                primary: true,
            },
            Chip {
                label: "peek",
                key: "p",
                primary: false,
            },
        ],
        Wait::Role(item) => {
            let mut chips = vec![
                Chip {
                    label: "open",
                    key: "↵",
                    primary: true,
                },
                Chip {
                    label: "peek",
                    key: "p",
                    primary: false,
                },
            ];
            if item.role.attention_seq.is_some() {
                chips.push(Chip {
                    label: "clear",
                    key: "x",
                    primary: false,
                });
            }
            chips
        }
        Wait::Hollywood(hollywood) => {
            if let Some(chips) = super::handoff_ui::handoff_chips(hollywood, wait.can_answer()) {
                return chips;
            }
            if !wait.can_answer() {
                vec![
                    Chip {
                        label: "peek",
                        key: "p",
                        primary: true,
                    },
                    Chip {
                        label: "open",
                        key: "↵",
                        primary: false,
                    },
                ]
            } else if hollywood.attention_user {
                vec![
                    Chip {
                        label: "allow",
                        key: "y",
                        primary: true,
                    },
                    Chip {
                        label: "deny",
                        key: "d",
                        primary: false,
                    },
                    Chip {
                        label: "peek",
                        key: "p",
                        primary: false,
                    },
                    Chip {
                        label: "open",
                        key: "↵",
                        primary: false,
                    },
                ]
            } else {
                vec![
                    Chip {
                        label: "open",
                        key: "↵",
                        primary: true,
                    },
                    Chip {
                        label: "peek",
                        key: "p",
                        primary: false,
                    },
                ]
            }
        }
        Wait::NoRequirement(_) => vec![
            Chip {
                label: "open",
                key: "↵",
                primary: true,
            },
            Chip {
                label: "peek",
                key: "p",
                primary: false,
            },
        ],
        Wait::Stage(item) => {
            if item.offline {
                vec![Chip {
                    label: "check",
                    key: "↵",
                    primary: true,
                }]
            } else {
                vec![Chip {
                    label: "start",
                    key: "s",
                    primary: true,
                }]
            }
        }
        Wait::Card(_) | Wait::Outward(_) => vec![
            Chip {
                label: "apply",
                key: "a",
                primary: true,
            },
            Chip {
                label: "cancel",
                key: "x",
                primary: false,
            },
            Chip {
                label: "show",
                key: "↵",
                primary: false,
            },
        ],
        Wait::Upgrade(_) => vec![Chip {
            label: "open",
            key: "↵",
            primary: true,
        }],
        Wait::Halted(_) => vec![Chip {
            label: "show",
            key: "↵",
            primary: true,
        }],
        Wait::Decision(item) => super::decision::chips(
            item.design.suggest_skip,
            !item.design.proposed_checks.is_empty(),
        ),
        Wait::Ready(_) => vec![
            Chip {
                label: "finish",
                key: "f",
                primary: true,
            },
            Chip {
                label: "hold",
                key: "q",
                primary: false,
            },
            Chip {
                label: "open",
                key: "↵",
                primary: false,
            },
        ],
    }
}

/// Default focused chip index when moving onto a waiting row: cards
/// land on `show ↵` so Enter opens the detail view; other rows land
/// on their primary chip (`allow y`, `peek p`, `start s`, `finish f`,
/// `open ↵`).
pub(crate) fn default_chip_index(wait: &Wait<'_>, chips: &[Chip]) -> usize {
    match wait {
        Wait::Card(_) | Wait::Outward(_) => chips.iter().position(|c| c.key == "↵").unwrap_or(0),
        _ => chips.iter().position(|c| c.primary).unwrap_or(0),
    }
}

/// The live row's glyph and text: `… sending to hollywood`,
/// `⠶ hollywood: <doing>`, `⚠ hollywood asks: <prompt>`, and
/// `○ hollywood is idle and has not answered · open ↵` when the
/// screen is idle and the line still has no reply.
pub(crate) fn live_head(live: &Live<'_>) -> (String, &'static str) {
    match live {
        Live::Pending => ("sending to hollywood".into(), "…"),
        Live::HandoffQueued {
            runner,
            model,
            effort,
        } => {
            let eff = effort
                .filter(|e| *e != "auto")
                .map(|e| format!("/{e}"))
                .unwrap_or_default();
            (
                format!(
                    "queued · waiting for handoff to {runner}/{model}{eff} (will deliver on commit)"
                ),
                "…",
            )
        }
        Live::BlockedQueue(reason) => (format!("queued · {reason}"), "…"),
        Live::Working(Some(doing)) => (format!("hollywood: {doing}"), "⠶"),
        Live::Working(None) => ("hollywood is working".into(), "⠶"),
        Live::Prompt(prompt) => (format!("hollywood asks: {prompt}"), "⚠"),
        Live::Idle => (
            "hollywood is idle and has not answered · open ↵".into(),
            "○",
        ),
    }
}

fn role_badge_label(role: &str) -> Option<String> {
    let badge = crate::studio::glyphs::RoleBadge::of_role(role)?;
    Some(match badge {
        crate::studio::glyphs::RoleBadge::Actor => {
            let tail = backlot_model::state::actor_task(role)
                .or_else(|| role.strip_prefix("actor-"))
                .filter(|s| !s.is_empty());
            match tail {
                Some(tail) => format!("{} {tail}", badge.glyph()),
                None => badge.glyph().to_string(),
            }
        }
        _ => badge.glyph().to_string(),
    })
}

fn format_card_action(action: &str) -> String {
    for verb in ["recast ", "restart ", "close ", "reopen "] {
        if let Some(rest) = action.strip_prefix(verb) {
            let split = rest
                .find(|c: char| c.is_whitespace() || c == ':' || c == '→')
                .unwrap_or(rest.len());
            let (role, tail) = rest.split_at(split);
            if let Some(badge) = role_badge_label(role) {
                return format!("{verb}{badge}{tail}");
            }
        }
    }
    action.to_string()
}

fn first_sentence(text: &str) -> &str {
    let end = text
        .char_indices()
        .find(|(_, c)| matches!(c, '.' | '?' | '!' | '\n'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(text.len());
    text[..end].trim()
}

fn ask_age(studio: &backlot_model::summary::StudioSummary, role: &str) -> Option<String> {
    let ts = studio
        .exchange
        .iter()
        .filter(|e| e.ask && e.who == role)
        .filter_map(|e| e.ts_ms)
        .max()?;
    super::reader_meta::age_label(Some(ts), crate::update_state::now_ms())
}

/// Whether any waiting item demands the user's direct attention (red urgency).
#[cfg(test)]
pub(crate) fn any_user_urgent(waits: &[Wait<'_>]) -> bool {
    waits.iter().any(|w| {
        matches!(w, Wait::Prompt(_) | Wait::Stage(_))
            || matches!(w, Wait::Role(r) if !r.asks)
            || matches!(
                w,
                Wait::Hollywood(h)
                    if h.attention_user
                        || super::handoff_ui::is_quota_or_error(h)
                        || matches!(
                            super::handoff_ui::handoff_phase(h),
                            Some("needs_approval" | "rolled_back")
                        )
            )
    })
}

/// Structured pieces of a waiting row's first line so painters can style
/// the verb, studio id, and trailing detail independently.
pub(crate) struct WaitParts {
    pub glyph: &'static str,
    pub verb: String,
    pub gap: &'static str,
    pub studio: String,
    pub rest: String,
}

/// The semantic colour a waiting row's indicator, glyph, and verb share.
pub(crate) fn glyph_colour(
    wait: &Wait<'_>,
    palette: &crate::chrome::palette::Palette,
) -> ratatui::style::Color {
    match wait {
        Wait::HollywoodQuestion(_) => palette.peach,
        Wait::Prompt(_) => palette.red,
        Wait::Role(item) if item.asks => palette.peach,
        Wait::Role(_) => palette.red,
        Wait::Hollywood(hollywood)
            if hollywood.attention_user
                || super::handoff_ui::is_quota_or_error(hollywood)
                || matches!(
                    super::handoff_ui::handoff_phase(hollywood),
                    Some("needs_approval" | "rolled_back")
                ) =>
        {
            palette.red
        }
        Wait::Hollywood(hollywood) if super::handoff_ui::is_handoff_active(hollywood) => {
            palette.accent
        }
        Wait::Hollywood(_) => palette.peach,
        Wait::Upgrade(_) => palette.peach,
        Wait::Halted(_) => palette.red,
        Wait::Decision(_) => palette.peach,
        Wait::NoRequirement(_) => palette.accent,
        Wait::Stage(item) if item.offline => palette.red,
        Wait::Stage(_) => palette.peach,
        Wait::Card(_) | Wait::Outward(_) => palette.accent,
        Wait::Ready(_) => palette.teal,
    }
}

/// Structured pieces of a waiting item's first line.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn wait_parts(wait: &Wait<'_>, local: &str, multi: bool) -> WaitParts {
    wait_parts_with_server(wait, local, multi, false)
}

pub(crate) fn wait_parts_with_server(
    wait: &Wait<'_>,
    local: &str,
    multi: bool,
    server_managed: bool,
) -> WaitParts {
    match wait {
        Wait::HollywoodQuestion(question) => {
            let age = (question.ts_ms > 0)
                .then_some(question.ts_ms)
                .and_then(|ts| {
                    super::reader_meta::age_label(Some(ts), crate::update_state::now_ms())
                })
                .map(|a| format!(" · {a}"))
                .unwrap_or_default();
            WaitParts {
                glyph: "?",
                verb: "ASKS".into(),
                gap: " ",
                studio: "hollywood".into(),
                rest: format!("{age} — {}", first_sentence(&question.headline)),
            }
        }
        Wait::Prompt(PromptItem {
            machine,
            studio,
            role,
        }) => {
            let seq = role.attention_seq.unwrap_or(0);
            let machine = machine_label(*machine, local, multi);
            let machine = if machine.is_empty() {
                String::new()
            } else {
                format!("{machine} · ")
            };
            let advice = crate::studio::role_row::prompt_advice_text(role)
                .map(|text| format!(" — {text}"))
                .unwrap_or_default();
            WaitParts {
                glyph: "×",
                verb: format!("PROMPT #{seq}"),
                gap: "  ",
                studio: studio.id.clone(),
                rest: format!(
                    " · {machine}{}{advice}",
                    crate::studio::glyphs::role_label(role)
                ),
            }
        }
        Wait::Role(RoleItem {
            machine,
            studio,
            role,
            asks,
        }) => {
            let machine = machine_label(*machine, local, multi);
            let machine = if machine.is_empty() {
                String::new()
            } else {
                format!("{machine} · ")
            };
            if *asks {
                let age = ask_age(studio, &role.role)
                    .map(|a| format!(" · {a}"))
                    .unwrap_or_default();
                let question = role.asks.as_deref().unwrap_or("a question");
                WaitParts {
                    glyph: "?",
                    verb: "ASKS".into(),
                    gap: " ",
                    studio: studio.id.clone(),
                    rest: format!(
                        " · {machine}{}{age} — {}",
                        crate::studio::glyphs::role_label(role),
                        first_sentence(question)
                    ),
                }
            } else {
                WaitParts {
                    glyph: "×",
                    verb: "NEEDS YOU".into(),
                    gap: " ",
                    studio: studio.id.clone(),
                    rest: format!(" · {machine}{}", crate::studio::glyphs::role_label(role)),
                }
            }
        }
        Wait::Hollywood(hollywood) => {
            if let Some((head, glyph)) =
                super::handoff_ui::handoff_wait_head(hollywood, crate::update_state::now_ms())
            {
                let rest = head
                    .strip_prefix("HOLLYWOOD  ")
                    .unwrap_or(&head)
                    .to_string();
                return WaitParts {
                    glyph,
                    verb: "HOLLYWOOD".into(),
                    gap: "  ",
                    studio: String::new(),
                    rest,
                };
            }
            if hollywood.attention_user {
                WaitParts {
                    glyph: "⚠",
                    verb: "HOLLYWOOD".into(),
                    gap: " ",
                    studio: String::new(),
                    rest: format!(
                        "asks: {}",
                        hollywood
                            .attention_detail
                            .as_deref()
                            .or(hollywood.attention.as_deref())
                            .unwrap_or("permission prompt")
                    ),
                }
            } else {
                WaitParts {
                    glyph: "!",
                    verb: "HOLLYWOOD".into(),
                    gap: " ",
                    studio: String::new(),
                    rest: "blocked".into(),
                }
            }
        }
        Wait::Upgrade(StudioItem { machine, studio }) => {
            let machine = machine_label(*machine, local, multi);
            let machine = if machine.is_empty() {
                String::new()
            } else {
                format!(" · {machine}")
            };
            let reason = if studio.unknown_kinds.is_empty() {
                "upgrade backlot".to_string()
            } else {
                format!("upgrade backlot ({})", studio.unknown_kinds.join(", "))
            };
            WaitParts {
                glyph: "!",
                verb: "UPGRADE".into(),
                gap: " ",
                studio: studio.id.clone(),
                rest: format!("{machine} · {reason}"),
            }
        }
        Wait::Halted(StudioItem { machine, studio }) => {
            let machine = machine_label(*machine, local, multi);
            let machine = if machine.is_empty() {
                String::new()
            } else {
                format!(" · {machine}")
            };
            let (who, why) = studio
                .halted
                .as_ref()
                .map(|h| (h.by.as_str(), h.reason.as_str()))
                .unwrap_or(("", ""));
            WaitParts {
                glyph: "!",
                verb: "HALTED".into(),
                gap: " ",
                studio: studio.id.clone(),
                rest: format!("{machine} · {who} — {why}"),
            }
        }
        Wait::Decision(item) => super::decision::wait_parts(item, local, multi),
        Wait::NoRequirement(StudioItem { machine, studio }) => {
            let machine = machine_label(*machine, local, multi);
            let machine = if machine.is_empty() {
                String::new()
            } else {
                format!(" · {machine}")
            };
            WaitParts {
                glyph: "✦",
                verb: "NEW".into(),
                gap: " ",
                studio: studio.id.clone(),
                rest: format!("{machine} · no requirement"),
            }
        }
        Wait::Stage(StageItem {
            machine,
            offline,
            studios,
        }) => {
            let machine = machine_label(*machine, local, multi);
            let machine = if machine.is_empty() {
                local.to_string()
            } else {
                machine.to_string()
            };
            if *offline {
                WaitParts {
                    glyph: "×",
                    verb: "OFFLINE".into(),
                    gap: " ",
                    studio: machine,
                    rest: String::new(),
                }
            } else {
                WaitParts {
                    glyph: "◌",
                    verb: if server_managed {
                        "SERVER STOPPED"
                    } else {
                        "STAGE STOPPED"
                    }
                    .into(),
                    gap: " ",
                    studio: machine,
                    rest: format!(
                        " · affects {studios} studio{}",
                        if *studios == 1 { "" } else { "s" }
                    ),
                }
            }
        }
        Wait::Card(card) => WaitParts {
            glyph: "◆",
            verb: format!("CARD {}", card.id),
            gap: "  ",
            studio: card.studio.clone(),
            rest: format!(" · {}", format_card_action(&card.action)),
        },
        Wait::Outward(item) => {
            let machine = machine_label(item.machine, local, multi);
            let rest = if machine.is_empty() {
                format!(" · {}", item.card.command)
            } else {
                format!(" · {machine} · {}", item.card.command)
            };
            WaitParts {
                glyph: "◆",
                verb: format!("CARD {}", item.card.id),
                gap: "  ",
                studio: item.studio.id.clone(),
                rest,
            }
        }
        Wait::Ready(ReadyItem {
            machine, studio, ..
        }) => {
            let machine = machine_label(*machine, local, multi);
            let machine = if machine.is_empty() {
                String::new()
            } else {
                format!(" · {machine}")
            };
            WaitParts {
                glyph: "✓",
                verb: "READY".into(),
                gap: " ",
                studio: studio.id.clone(),
                rest: format!(
                    "{machine} · {}/{} tasks accepted",
                    studio.tasks_done, studio.tasks_total
                ),
            }
        }
    }
}

/// The row's glyph and head text.
#[cfg(test)]
pub(crate) fn wait_head(wait: &Wait<'_>, local: &str, multi: bool) -> (String, &'static str) {
    let p = wait_parts(wait, local, multi);
    (
        format!("{}{}{}{}", p.verb, p.gap, p.studio, p.rest),
        p.glyph,
    )
}

/// The second line the needs-you rows carry — a role's what or
/// question, Hollywood's block, a new studio's next step.
pub(crate) fn detail_text(wait: &Wait<'_>) -> Option<String> {
    match wait {
        // A prompt row whose runner cannot answer says where to answer
        // instead of naming keys that would send nothing; the command
        // the picker asks about stays the detail.
        Wait::Prompt(item) if !item.role.can_answer_prompt => {
            let advice = crate::studio::role_row::prompt_advice_text(item.role);
            Some(match (item.role.attention_detail.as_deref(), advice) {
                (Some(ask), Some(advice)) => {
                    format!("{ask} · {advice} · answer in its terminal (Enter)")
                }
                (Some(ask), None) => format!("{ask} · answer in its terminal (Enter)"),
                (None, Some(advice)) => format!("{advice} · answer in its terminal (Enter)"),
                (None, None) => "answer in its terminal (Enter)".into(),
            })
        }
        Wait::Prompt(item) => crate::studio::role_row::prompt_advice_text(item.role),
        Wait::Role(item) if item.asks => Some(
            item.role
                .asks
                .clone()
                .unwrap_or_else(|| "a question".into()),
        ),
        Wait::HollywoodQuestion(question) => Some(question.headline.clone()),
        Wait::Role(item) => Some(
            item.role
                .attention_detail
                .as_deref()
                .or(item.role.attention.as_deref())
                .unwrap_or("needs you")
                .to_string(),
        ),
        // A runner with no approval key cannot take the decision here:
        // the row says where to answer instead of naming `y`/`d`.
        Wait::Hollywood(hollywood) => {
            if let Some(detail) = super::handoff_ui::handoff_wait_detail(hollywood) {
                return Some(detail);
            }
            if !wait.can_answer() {
                Some("answer in its terminal (Enter)".into())
            } else if hollywood.attention_user {
                Some("allow once with y, deny with d, peek with p, open with Enter".into())
            } else {
                Some("blocked on a person — open its terminal".into())
            }
        }
        Wait::Decision(item) => super::decision::detail_lines(item).into_iter().next(),
        Wait::NoRequirement(item) => Some(format!(
            "next: {}",
            crate::panel::data::next_step(item.studio).unwrap_or("tell the producer what to build")
        )),
        _ => None,
    }
}

/// The row's action label — what `pending` compares against.
pub(crate) fn target_label<'a>(wait: &'a Wait<'a>) -> &'a str {
    match wait {
        Wait::Prompt(item) => &item.role.role,
        Wait::Role(item) => &item.role.role,
        Wait::Hollywood(_) | Wait::HollywoodQuestion(_) => "hollywood",
        Wait::NoRequirement(item) | Wait::Upgrade(item) | Wait::Halted(item) => &item.studio.id,
        Wait::Decision(item) => &item.studio.id,
        Wait::Stage(item) => item.machine.unwrap_or("Local"),
        Wait::Card(card) => &card.id,
        Wait::Outward(item) => &item.card.id,
        Wait::Ready(item) => &item.studio.id,
    }
}

/// The 40-column read: `× #7 director` for a prompt — the kind word
/// and the studio go when the row cannot hold them.
pub(crate) fn ultra_head(wait: &Wait<'_>, _local: &str, _multi: bool) -> String {
    match wait {
        Wait::Prompt(item) => format!(
            "#{} {}",
            item.role.attention_seq.unwrap_or(0),
            item.role.name
        ),
        Wait::Role(item) if item.asks => item.role.name.clone(),
        Wait::Role(item) => format!("needs {}", item.role.name),
        Wait::Hollywood(_) | Wait::HollywoodQuestion(_) => "hollywood".into(),
        Wait::NoRequirement(item) | Wait::Upgrade(item) | Wait::Halted(item) => {
            item.studio.id.clone()
        }
        Wait::Decision(item) => {
            format!(
                "{} {}",
                item.studio.id,
                super::decision::badge_label(item.design)
            )
        }
        _ => String::new(),
    }
}
