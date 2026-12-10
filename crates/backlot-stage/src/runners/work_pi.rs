//! Bounded panel recognition for `pi`'s `ExtensionSelectorComponent`
//! permission dialog (`backlot permission:`).

use super::{prompt, work};

/// Bounds and selection metadata of a live `pi` permission panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Panel {
    pub(crate) start: usize,
    pub(crate) body_start: usize,
    pub(crate) end: usize,
    pub(crate) yes_line: usize,
    pub(crate) yes_selected: bool,
}

fn is_border_rule(line: &str) -> bool {
    !line.starts_with(char::is_whitespace) && work::is_full_width_rule(line)
}

fn all_blank(lines: &[&str]) -> bool {
    lines.iter().all(|l| l.trim().is_empty())
}

fn is_non_footer_line(line: &str, trimmed: &str) -> bool {
    work::is_full_width_rule(line)
        || work::pi_working(line)
        || trimmed == ">"
        || trimmed.starts_with("> ")
        || trimmed == "›"
        || trimmed.starts_with("› ")
        || trimmed == "❯"
        || trimmed.starts_with("❯ ")
        || trimmed.starts_with("```")
        || trimmed.starts_with("$ ")
        || trimmed.starts_with("Took ")
        || trimmed.starts_with("• ")
}

fn valid_footer(after: &[&str]) -> bool {
    let mut non_empty = 0;
    for &line in after {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        non_empty += 1;
        if non_empty > 3 || is_non_footer_line(line, trimmed) {
            return false;
        }
    }
    true
}

fn option_rows(below: &[&str]) -> Option<(usize, bool, usize)> {
    let no_off = below
        .iter()
        .rposition(|l| matches!(l.trim(), "No" | "→ No"))?;
    let yes_off = below[..no_off]
        .iter()
        .rposition(|l| matches!(l.trim(), "Yes" | "→ Yes"))?;
    if !all_blank(&below[yes_off + 1..no_off]) {
        return None;
    }
    let yes_sel = below[yes_off].trim().starts_with("→ ");
    let no_sel = below[no_off].trim().starts_with("→ ");
    if yes_sel == no_sel {
        return None;
    }
    Some((yes_off, yes_sel, no_off))
}

fn valid_question(lines: &[&str]) -> bool {
    let flat = prompt::joined(&lines.join("\n"));
    let Some((before_prefix, after_prefix)) = flat.split_once("backlot permission:") else {
        return false;
    };
    let Some((cmd, trailing)) = after_prefix.rsplit_once("Run this shell command?") else {
        return false;
    };
    before_prefix.trim().is_empty() && !cmd.trim().is_empty() && trailing.trim().is_empty()
}

const CANCEL_HINTS: &[&str] = &["esc cancel", "escape/ctrl+c cancel", "escape cancel"];

fn valid_hint(lines: &[&str]) -> bool {
    let flat = prompt::joined(&lines.join("\n"));
    flat.contains("enter select") && CANCEL_HINTS.iter().any(|hint| flat.contains(hint))
}

/// Locate a live, non-spoofed `pi` permission panel on screen.
pub(crate) fn find_panel(lines: &[&str]) -> Option<Panel> {
    let end = lines.iter().rposition(|l| is_border_rule(l))?;
    if !valid_footer(&lines[end + 1..]) {
        return None;
    }
    let bottom_rule = lines[end].trim_end();
    let top = lines[..end]
        .iter()
        .rposition(|l| is_border_rule(l) && l.trim_end() == bottom_rule);
    let (start, body_start) = match top {
        Some(t) => {
            let inner = &lines[t + 1..end];
            let rel = prompt::phrase_line(inner, "backlot permission:")?;
            if !all_blank(&inner[..rel]) {
                return None;
            }
            (t, t + 1)
        }
        // Headless top-scrolled fallback only when no top border rule
        // or non-empty prose appears above the header.
        None => {
            let rel = prompt::phrase_line(&lines[..end], "backlot permission:")?;
            if !all_blank(&lines[..rel]) {
                return None;
            }
            (rel, rel)
        }
    };
    let body = &lines[body_start..end];
    let header_rel = prompt::phrase_line(body, "backlot permission:")?;
    let below_header = &body[header_rel + 1..];
    let (yes_off, yes_selected, no_off) = option_rows(below_header)?;
    if !valid_question(&body[header_rel..header_rel + 1 + yes_off]) {
        return None;
    }
    if !valid_hint(&below_header[no_off + 1..]) {
        return None;
    }
    Some(Panel {
        start,
        body_start,
        end,
        yes_line: body_start + header_rel + 1 + yes_off,
        yes_selected,
    })
}

/// Whether `screen` ends with a live `pi` permission dialog.
pub(crate) fn pi_permission_dialog(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    find_panel(&lines).is_some()
}

/// Whether the live `pi` permission dialog currently highlights `→ Yes`.
pub(crate) fn yes_selected(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    find_panel(&lines).is_some_and(|p| p.yes_selected)
}

#[cfg(test)]
#[path = "work_pi_tests.rs"]
mod tests;
