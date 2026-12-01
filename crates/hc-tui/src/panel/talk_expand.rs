//! The selected entry's in-place expansion: a talk line's full snippet
//! and body excerpt, wrapped under the glyph, and a role row's recent
//! progress trail. Pure projections — `rows` sizes them and `draw`
//! paints them.

use backlot_model::summary::{RoleProgress, RoleSummary, StudioExchange};

use crate::chrome::text::{display_width, truncate_end, wrap_text};

/// The most lines one talk entry may take in place.
pub(super) const TALK_CAP: usize = 12;
/// The most notes a role's trail may show.
pub(super) const TRAIL_CAP: usize = 8;
/// The dim hint that says Enter opens the whole file.
pub(super) const OPEN_HINT: &str = "⏎ open";

/// One wrapped line of a selected talk entry. `hint` draws the dim
/// `⏎ open` at the end of the line; `dim` paints the whole line as a
/// marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TalkLine {
    pub text: String,
    pub hint: bool,
    pub dim: bool,
}

/// `text` plus the `body` excerpt, one wrapped line each, capped at
/// [`TALK_CAP`] and never beyond what the block has room for. Over the
/// cap the last line reads `…` (+ `⏎ open` when Enter can open the
/// file). `older` names lines older than the drawn window.
pub(super) fn talk_expansion_capped(
    line: &StudioExchange,
    width: usize,
    cap: usize,
    older: usize,
) -> Vec<TalkLine> {
    if cap == 0 {
        return Vec::new();
    }
    let width = width.max(1);
    let mut lines: Vec<TalkLine> = Vec::new();
    let mut push_paragraph = |text: &str| {
        for wrapped in wrap_text(text, width) {
            lines.push(TalkLine {
                text: wrapped,
                hint: false,
                dim: false,
            });
        }
    };
    push_paragraph(&line.text);
    if let Some(body) = line.body.as_deref() {
        for paragraph in body.lines() {
            push_paragraph(paragraph);
        }
    }
    if lines.is_empty() {
        lines.push(TalkLine {
            text: String::new(),
            hint: false,
            dim: false,
        });
    }
    let has_file = line.file.is_some();
    if older > 0 {
        // The oldest drawn line names the lines the budget hides.
        lines.truncate(cap.saturating_sub(1));
        let text = if has_file {
            format!("… +{older} older · {OPEN_HINT}")
        } else {
            format!("… +{older} older")
        };
        lines.push(TalkLine {
            text,
            hint: false,
            dim: true,
        });
    } else if lines.len() > cap {
        lines.truncate(cap - 1);
        lines.push(TalkLine {
            text: "…".into(),
            hint: has_file,
            dim: true,
        });
    } else if has_file && lines.len() < cap {
        lines.push(TalkLine {
            text: String::new(),
            hint: true,
            dim: false,
        });
    }
    lines.truncate(cap);
    lines
}

/// [`talk_expansion_capped`] at the full cap with no hidden older
/// lines.
#[cfg(test)]
pub(super) fn talk_expansion(line: &StudioExchange, width: usize) -> Vec<TalkLine> {
    talk_expansion_capped(line, width, TALK_CAP, 0)
}

/// The newest notes a role's trail shows, newest first.
pub(super) fn trail_expansion(role: &RoleSummary) -> &[RoleProgress] {
    let len = role.recent_progress.len().min(TRAIL_CAP);
    &role.recent_progress[..len]
}

/// Whether `text` is only a title or a bookkeeping line — the case
/// where the resting row appends the body's first clause. Deliberately
/// simple: a bookkeeping opening word or a bare `report` tail, else a
/// short line with no sentence punctuation.
pub(super) fn title_or_bookkeeping(text: &str) -> bool {
    let trimmed = text.trim().trim_end_matches('…').trim();
    let lower = trimmed.to_lowercase();
    if trimmed.starts_with("已记录")
        || ["recorded", "logged", "noted"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        || lower.ends_with("report")
        || trimmed.ends_with("报告")
    {
        return true;
    }
    let words = trimmed.split_whitespace().count();
    let no_punctuation = !trimmed
        .chars()
        .any(|c| matches!(c, '.' | '!' | '?' | '。' | '！' | '？'));
    no_punctuation && words <= 8 && display_width(trimmed) <= 60
}

/// The first clause of a body excerpt: its first line, up to the first
/// sentence, dash or semicolon boundary.
pub(super) fn first_clause(body: &str) -> Option<String> {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty())?;
    let cut = line
        .char_indices()
        .find(|(_, c)| matches!(c, '.' | ';' | '—' | '。' | '；'))
        .map(|(i, _)| i)
        .unwrap_or(line.len());
    let clause = truncate_end(line[..cut].trim(), 80);
    (!clause.is_empty()).then_some(clause)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, body: Option<&str>, file: Option<&str>) -> StudioExchange {
        StudioExchange {
            seq: 1,
            who: "producer".into(),
            via: None,
            to: Some("user".into()),
            kind: Some("tell".into()),
            ask: false,
            task: None,
            ts_ms: Some(1_000),
            text: text.into(),
            body: body.map(str::to_string),
            file: file.map(str::to_string),
            dropped_reason: None,
        }
    }

    #[test]
    fn a_talk_expansion_wraps_the_body_and_hints_the_file() {
        let body = "Started the v2 investigation with five read-only tracks. \
                    The baseline comes first, then history, the write side and \
                    the warm chain in parallel.";
        let lines = talk_expansion(
            &line("v2 investigation started", Some(body), Some("reports/1.md")),
            28,
        );
        assert!(lines.len() > 2, "the body wraps: {lines:?}");
        assert!(lines.iter().all(|l| display_width(&l.text) <= 28));
        let last = lines.last().unwrap();
        assert!(last.hint, "a file gets the dim open hint");
    }

    #[test]
    fn a_long_talk_expansion_ends_with_the_open_marker_at_twelve_lines() {
        let body = "word ".repeat(400);
        let lines = talk_expansion(&line("a title", Some(&body), Some("reports/1.md")), 20);
        assert_eq!(lines.len(), TALK_CAP);
        assert_eq!(lines.last().unwrap().text, "…");
        assert!(lines.last().unwrap().hint);
    }

    #[test]
    fn the_title_rule_reads_bookkeeping_and_bare_titles_only() {
        assert!(title_or_bookkeeping("recorded AD-6 and the plan"));
        assert!(title_or_bookkeeping("memory quality results summary"));
        assert!(title_or_bookkeeping("acme-shop integration report"));
        assert!(!title_or_bookkeeping("Checkout verified on staging."));
        assert!(!title_or_bookkeeping(
            "We changed the cache key and reran the suite."
        ));
        assert_eq!(
            first_clause("Cache key was stale; the new key is derived. More."),
            Some("Cache key was stale".to_string())
        );
    }
}
