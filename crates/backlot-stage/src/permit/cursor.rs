//! cursor-agent's approval pickers (S12f): what a picker asks —
//! a shell command, a file target, or nothing the stage can name —
//! and whether a file target resolves strictly inside the role's
//! own work area. Detection lives in [`crate::runners::work`];
//! this file reads the picker's question and bounds `y` to paths
//! the stage can vouch for.

use std::path::{Component, Path};

use crate::runners::work;

/// What a cursor approval-picker screen asks for (S12f).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorAsk<'a> {
    /// `Run this command?` — a shell command the block already
    /// shows; the env check reads it like any other.
    Shell,
    /// A file picker — `Write to this file?`, `Write this file?`,
    /// `Read this file?`, `Delete this file?` or `Proceed with
    /// this edit?` — and the path it names when one could be
    /// read. `None` when no complete path is shown: a truncated
    /// `...` one counts unread.
    File(Option<&'a str>),
    /// A picker naming none of the measured questions — an mcp or
    /// web prompt, say — the stage cannot identify what it asks.
    Unknown,
}

/// The question lines the file pickers open with — the S12e
/// capture's `Write to this file?`, the manifest's `Write`/`Read`/
/// `Delete this file?` and `Proceed with this edit?`.
const CURSOR_FILE_QUESTIONS: &[&str] = &[
    "Write to this file?",
    "Write this file?",
    "Read this file?",
    "Delete this file?",
    "Proceed with this edit?",
];

const CURSOR_ALLOWLIST_VERBS: &[&str] = &["Write", "Read", "Delete", "Edit", "File"];

/// The picker region's lines — everything below the last
/// full-width `─` divider, or the whole screen when none is on it.
/// An answered picker's scrollback sits above that divider: the
/// question and target are read where the live picker is.
fn picker_region(screen: &str) -> Vec<&str> {
    let lines: Vec<&str> = screen.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| work::is_full_width_rule(l))
        .map_or(0, |i| i + 1);
    lines[start..].to_vec()
}

fn is_truncated_path(p: &str) -> bool {
    p.is_empty() || p.contains("...") || p.contains('…')
}

/// Whether `lines[q..cur]` matches Cursor's real layout between the shell
/// question and the option cursor (blank lines or `Not in allowlist:` only),
/// excluding diff preview bodies and other picker types (`→ Proceed`).
fn valid_shell_question_gap(lines: &[&str], q: usize, cur: usize) -> bool {
    if cur <= q || cur - q > 5 {
        return false;
    }
    if lines[cur].trim_start().starts_with("→ Proceed") {
        return false;
    }
    lines[q + 1..cur].iter().all(|l| {
        let t = l.trim();
        t.is_empty() || t.starts_with("Not in allowlist:")
    })
}

/// Whether `lines[q..cur]` matches Cursor's real layout between a file
/// question and the option cursor (blank lines and at most one `in <path>`),
/// preventing diff preview lines higher up from spoofing the picker.
fn valid_file_question_gap(lines: &[&str], q: usize, cur: usize) -> bool {
    if cur <= q || cur - q > 4 {
        return false;
    }
    let mut in_lines = 0usize;
    for l in &lines[q + 1..cur] {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("in ") {
            in_lines += 1;
            if in_lines > 1 {
                return false;
            }
            continue;
        }
        return false;
    }
    true
}

/// The question a cursor picker asks, when the screen shows one —
/// `None` off a picker screen. Only exact question lines immediately
/// preceding the live `→` option cursor (with no diff preview lines
/// between them) qualify, so diff preview bodies containing
/// `Run this command?` or `Write to this file?` cannot spoof the ask.
pub fn cursor_ask(screen: &str) -> Option<CursorAsk<'_>> {
    if !work::cursor_approval_picker(screen) {
        return None;
    }
    let lines = picker_region(screen);
    let Some(cur) = lines.iter().rposition(|l| l.trim_start().starts_with("→ ")) else {
        return Some(CursorAsk::Unknown);
    };
    let question = lines[..cur].iter().rposition(|l| {
        let t = l.trim();
        t == "Run this command?" || CURSOR_FILE_QUESTIONS.contains(&t)
    });
    match question {
        None => Some(CursorAsk::Unknown),
        Some(q) if lines[q].trim() == "Run this command?" => {
            if valid_shell_question_gap(&lines, q, cur) {
                Some(CursorAsk::Shell)
            } else {
                Some(CursorAsk::Unknown)
            }
        }
        Some(q) => {
            if valid_file_question_gap(&lines, q, cur) {
                Some(CursorAsk::File(cursor_file_target(&lines, q, cur)))
            } else {
                Some(CursorAsk::Unknown)
            }
        }
    }
}

/// Extract an `Add <Verb>(<path>) to allowlist` option target strictly from
/// the picker option list below the `→` cursor (never from diff preview lines
/// above `→`).
fn parse_allowlist_target<'a>(lines: &[&'a str], cur: usize) -> Option<&'a str> {
    let mut found: Option<&'a str> = None;
    for l in &lines[cur + 1..] {
        let trimmed = l.trim();
        if trimmed.is_empty() || work::is_full_width_rule(l) || trimmed.starts_with("←/→") {
            break;
        }
        let Some(rest) = trimmed.strip_prefix("Add ") else {
            continue;
        };
        let Some(open) = rest.find('(') else {
            continue;
        };
        let verb = &rest[..open];
        if !CURSOR_ALLOWLIST_VERBS.contains(&verb) {
            continue;
        }
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.rfind(") to allowlist") else {
            continue;
        };
        let tail = &after_open[close + ") to allowlist".len()..];
        if !matches!(tail, "" | "?" | "? (tab)" | " (tab)") {
            continue;
        }
        let path = &after_open[..close];
        if found.is_some() {
            // Ambiguous multiple Add lines: fail closed.
            return None;
        }
        found = Some(path);
    }
    found
}

/// The path a file picker names, as displayed: `Add <Verb>(<path>) to
/// allowlist?` strictly from the options below `→`, and/or the ` in <path>`
/// line strictly between the question and `→`. When both appear, they must
/// agree (or the full allowlist path must match the truncated `in` suffix);
/// any truncation without a complete agreeing path counts as unread.
fn cursor_file_target<'a>(lines: &[&'a str], question: usize, cur: usize) -> Option<&'a str> {
    let add = parse_allowlist_target(lines, cur);
    let in_path = lines[question + 1..cur]
        .iter()
        .find_map(|l| l.trim().strip_prefix("in "));
    match (add, in_path) {
        (Some(a), Some(i)) => {
            if is_truncated_path(a) {
                return None;
            }
            if is_truncated_path(i) {
                let suffix = i
                    .trim_start_matches("...")
                    .trim_start_matches('…');
                (!suffix.is_empty() && a.ends_with(suffix)).then_some(a)
            } else {
                (a == i).then_some(a)
            }
        }
        (Some(a), None) => (!is_truncated_path(a)).then_some(a),
        (None, Some(i)) => (!is_truncated_path(i)).then_some(i),
        (None, None) => None,
    }
}

/// A cursor file picker's reach is checked against the role's own
/// work area (S12f): `y` may go out only for a target that resolves
/// strictly inside it — never `.git`, `.commandcode`, `cursor` state
/// or secret paths — while a target the screen cannot be read, or a
/// picker whose question names nothing measured, is the user's outright.
/// Any other runner, or the shell picker, answers `false` — the
/// block's own env check already reads those.
pub fn cursor_needs_user(runner: &str, screen: &str, area: &Path) -> bool {
    if runner != "cursor" {
        return false;
    }
    match cursor_ask(screen) {
        Some(CursorAsk::File(Some(target))) => !inside_area(target, area),
        Some(CursorAsk::File(None)) | Some(CursorAsk::Unknown) => true,
        _ => false,
    }
}

/// `target` strictly inside `area`: the displayed path must be
/// absolute, name no `..` component, and resolve — symlink-aware,
/// including dangling symlinks — to a descendant of the resolved area
/// naming no secret path or protected component (`.git`, `.commandcode`,
/// `.cursor`, `cursor`).
fn inside_area(target: &str, area: &Path) -> bool {
    let path = Path::new(target);
    if !path.is_absolute()
        || !area.is_absolute()
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }
    let Ok(resolved) = crate::readonly_path::resolve_path(path) else {
        return false;
    };
    let Ok(base) = crate::readonly_path::resolve_path(area) else {
        return false;
    };
    if crate::permit_cmd::secret_path(&resolved) {
        return false;
    }
    let Ok(rel) = resolved.strip_prefix(&base) else {
        return false;
    };
    !rel.as_os_str().is_empty()
        && rel.components().all(|c| {
            !matches!(c, Component::ParentDir)
                && !matches!(
                    c.as_os_str().to_str(),
                    Some(".git" | ".commandcode" | ".cursor" | "cursor")
                )
        })
}
