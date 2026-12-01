//! D5 one-line progress & active command types and helpers, shared
//! between events, reduced state, summaries, `backlot status`, and
//! the panel.

use serde::{Deserialize, Serialize};

/// Maximum Unicode scalar characters kept in one `role.progress` text.
pub const MAX_PROGRESS_CHARS: usize = 200;

/// Maximum Unicode scalar characters kept in one `RoleSummary.running` command.
pub const MAX_RUNNING_CHARS: usize = 60;

/// The newest notes a role's summary keeps for its progress trail.
pub const MAX_RECENT_PROGRESS: usize = 5;

/// What a `role.progress` note is: a plain step note, a confirmed fact,
/// the approach a role settled on, or a milestone it reached. The
/// default is [`ProgressKind::Note`], and it is skipped on the wire so
/// older ledgers replay and older readers see the event they know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressKind {
    #[default]
    Note,
    Finding,
    Decision,
    Milestone,
}

impl ProgressKind {
    /// The CLI spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ProgressKind::Note => "note",
            ProgressKind::Finding => "finding",
            ProgressKind::Decision => "decision",
            ProgressKind::Milestone => "milestone",
        }
    }

    /// The CLI spelling back to a kind — only the four known words.
    pub fn parse(raw: &str) -> Option<ProgressKind> {
        match raw {
            "note" => Some(ProgressKind::Note),
            "finding" => Some(ProgressKind::Finding),
            "decision" => Some(ProgressKind::Decision),
            "milestone" => Some(ProgressKind::Milestone),
            _ => None,
        }
    }

    /// True for the default, which is never written.
    pub fn is_note(&self) -> bool {
        *self == ProgressKind::Note
    }
}

/// The role's latest `role.progress` report from the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleProgress {
    pub text: String,
    #[serde(default, skip_serializing_if = "ProgressKind::is_note")]
    pub kind: ProgressKind,
    pub ts_ms: u64,
}

/// The deepest descendant command currently running under a working role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleRunning {
    pub cmd: String,
    #[serde(default)]
    pub since_ms: u64,
}

/// Normalize progress text: fold line/tab separators into spaces, strip
/// other control characters, collapse whitespace runs to single spaces,
/// and cap at [`MAX_PROGRESS_CHARS`].
pub fn normalize_progress_text(raw: &str) -> String {
    let stripped: String = raw
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    let one_line = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line
        .chars()
        .take(MAX_PROGRESS_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Cap a joined process argv string for summary publication (`running.cmd`).
pub fn cap_running(cmd: &str) -> String {
    cmd.chars().take(MAX_RUNNING_CHARS).collect()
}

/// Whether a `role.progress` note marks an ongoing long-running job
/// (`job: ...`), which keeps an actor active for nudge and escalation
/// clocks even while its runner reports idle.
pub fn is_job_progress(text: &str) -> bool {
    text.starts_with("job:")
}

/// Cap a progress text read from ledger state to [`MAX_PROGRESS_CHARS`].
pub(crate) fn cap_progress(text: &str) -> String {
    text.chars().take(MAX_PROGRESS_CHARS).collect()
}

/// Append-time check for stored `role.progress` text.
pub(crate) fn valid_progress_text(text: &str) -> Result<(), &'static str> {
    if text.is_empty() {
        return Err("progress text must be nonempty");
    }
    if text.chars().count() > MAX_PROGRESS_CHARS {
        return Err("progress text exceeds 200 characters");
    }
    if text.chars().any(char::is_control) {
        return Err("progress text must be a single line without control characters");
    }
    Ok(())
}

/// `2h`, `3m`, `12s` — compact duration/age shared across the summary
/// views, `backlot status`, and stage stall diagnostics.
pub fn age_short(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}h", s / 3600)
    } else if s >= 60 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}
