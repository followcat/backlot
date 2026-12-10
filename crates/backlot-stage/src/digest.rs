//! Merging a role's pending items into one digest (S9d): when two
//! or more items wait on the same send the stage writes
//! `messages/digest-<top seq>.md` and sends the one `[backlot]` line
//! that names it. Each item gets a heading with its label and seq —
//! a stage-written notice inlines the body it generated, a
//! role-written file (`tell`/`ask`/`dispatch`) and a report name
//! their path, and a file-less message shows its own send line.

use std::fmt::Write;
use std::fs;
use std::path::Path;

use backlot_model::state::{Message, ReportRecord};

use crate::notices;

/// One queued thing a role is owed — a queued message or a report.
#[derive(Debug, Clone, PartialEq)]
pub enum OutItem {
    Message(Message),
    Report(ReportRecord),
}

impl OutItem {
    /// The queued event's seq — what `message.delivered` targets.
    pub fn seq(&self) -> u64 {
        match self {
            OutItem::Message(m) => m.seq,
            OutItem::Report(r) => r.seq,
        }
    }

    /// When the item was queued (`message.queued`'s time) — the wake
    /// coalesce window's clock.
    pub fn ts_ms(&self) -> u64 {
        match self {
            OutItem::Message(m) => m.ts_ms,
            OutItem::Report(r) => r.ts_ms,
        }
    }

    /// The heading word — the notice's label for a stage-written
    /// file, the message's own purpose, `tell` for a person's file,
    /// `report` for a report.
    pub fn label(&self) -> String {
        match self {
            OutItem::Message(m) => notices::label(m)
                .map(str::to_string)
                .or_else(|| m.purpose.clone())
                .unwrap_or_else(|| "tell".into()),
            OutItem::Report(_) => "report".into(),
        }
    }
}

/// `messages/digest-<top seq>.md` — the file a merged send names,
/// stable across a resend after a crash.
pub fn file_name(items: &[OutItem]) -> String {
    let top = items.iter().map(OutItem::seq).max().unwrap_or(0);
    format!("messages/digest-{top}.md")
}

/// Where an item sits in the digest — the one place the order
/// lives (design.md lists it too): the notices that need a hand
/// first — `blocked`, `at-cap`, `delivered`, `rework`, then the
/// attention family `attention`, `denied`, `stalled`, `lost`,
/// `owed`, `over budget` — then what roles wrote each other,
/// reports and the producer's factual `verdict`, in seq order,
/// then the bookkeeping `req`, `nudge`, `resumed`, `recovered`.
/// The outbox sorts on `(rank, seq)`.
pub(crate) fn rank(it: &OutItem) -> u8 {
    match it {
        OutItem::Report(_) => 11,
        OutItem::Message(m) => match notices::label(m).or(m.purpose.as_deref()).unwrap_or("") {
            "blocked" => 1,
            "at-cap" => 2,
            "delivered" => 3,
            "rework" => 4,
            "outward" => 4,
            "attention" | "question" => 5,
            "denied" => 6,
            "stalled" | "looping" => 7,
            "lost" => 8,
            "owed" => 9,
            "over budget" => 10,
            "verdict" => 11,
            "no progress" => 12,
            "req" => 12,
            "nudge" => 13,
            "resumed" => 14,
            "recovered" => 15,
            // A resume's prompt-changed notice: bookkeeping, last.
            "prompt" => 16,
            // A person's message (`tell`/`ask`/`dispatch`, `plan`)
            // or an unlabelled source — after the notices.
            _ => 11,
        },
    }
}

/// The digest body, items already in send order: one `## <label>
/// (seq <n>)` section each. A stage-written notice's body is inlined;
/// a role-written file and a report are named by path; a file-less
/// message shows the `[backlot]` line it would have sent alone.
#[cfg_attr(not(test), allow(dead_code))]
pub fn body(items: &[OutItem], dir: &Path) -> String {
    body_named(items, dir, dir)
}

/// [`body`] with a separate `name_dir` for the paths it names — the
/// machine studio mirror for a machine role (B4 slice 4), so the digest's
/// "read <path>" lines point where the role can read them, while the
/// bodies are read from the hub `dir`.
pub fn body_named(items: &[OutItem], dir: &Path, name_dir: &Path) -> String {
    let mut out = String::new();
    for it in items {
        if let OutItem::Message(m) = it
            && crate::producer_inbox::small_message(m)
            && let Some(source) = m.source_seq
        {
            let _ = writeln!(
                out,
                "## {} (seq {}, source {})\n",
                it.label(),
                it.seq(),
                source
            );
        } else {
            let _ = writeln!(out, "## {} (seq {})\n", it.label(), it.seq());
        }
        match it {
            OutItem::Message(m) => match (m.source_seq.is_some(), m.file.as_deref()) {
                // A stage-written notice: inline the body it wrote. A
                // `prompt` notice is the stage's own words too and inlines
                // the same way, so a digest carries the line itself.
                (_, Some(f)) if matches!(m.purpose.as_deref(), Some("prompt" | "house_rules")) => {
                    match fs::read_to_string(dir.join(f)) {
                        Ok(text) => {
                            out.push_str(text.trim_end());
                            out.push('\n');
                        }
                        Err(_) => {
                            let _ = writeln!(out, "read {}", name_dir.join(f).display());
                        }
                    }
                }
                (true, Some(f)) => match fs::read_to_string(dir.join(f)) {
                    Ok(text) => {
                        out.push_str(text.trim_end());
                        out.push('\n');
                    }
                    // The file is gone — name it instead of failing.
                    Err(_) => {
                        let _ = writeln!(out, "read {}", name_dir.join(f).display());
                    }
                },
                // A role-written file is named, never inlined.
                (_, Some(f)) => {
                    let _ = writeln!(out, "read {}", name_dir.join(f).display());
                }
                // A file-less message shows its own send line.
                _ => {
                    let _ = writeln!(
                        out,
                        "{}",
                        crate::deliver::line(&m.from, &m.to, None, m.purpose.as_deref(), name_dir)
                    );
                }
            },
            OutItem::Report(r) => {
                let _ = writeln!(out, "read {}", name_dir.join(&r.file).display());
            }
        }
        out.push('\n');
    }
    out
}
