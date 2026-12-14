//! Bounded panel recognition for `omp`'s `ctx.ui.confirm` rounded box
//! permission dialog (`╭─ backlot permission ─...─╮` ... `╰─...─╯`).

use super::{prompt, work};

/// Bounds and selection metadata of a live `omp` permission dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Panel {
    pub(crate) start: usize,
    pub(crate) body_start: usize,
    pub(crate) end: usize,
    pub(crate) yes_line: usize,
    pub(crate) yes_selected: bool,
}

fn is_top_border(line: &str) -> bool {
    let t = line.trim_end();
    t.starts_with("╭─") && t.contains("backlot permission") && t.ends_with('╮')
}

fn is_bottom_border(line: &str) -> bool {
    let t = line.trim_end();
    if !t.starts_with('╰') || !t.ends_with('╯') {
        return false;
    }
    let inner = &t['╰'.len_utf8()..t.len() - '╯'.len_utf8()];
    inner.chars().count() >= 4 && inner.chars().all(|c| c == '─')
}

/// Strip `omp`'s left/right vertical box borders (`│ ... │`) from one body line.
pub(crate) fn strip_box_line(line: &str) -> Option<&str> {
    let t = line.trim_end();
    let rest = t.strip_prefix('│')?;
    let inner = rest.strip_suffix('│')?;
    Some(inner)
}

fn all_blank(lines: &[&str]) -> bool {
    lines.iter().all(|l| l.trim().is_empty())
}

fn is_non_footer_line(line: &str, trimmed: &str) -> bool {
    work::is_full_width_rule(line)
        || is_top_border(line)
        || is_bottom_border(line)
        || trimmed.starts_with("π >")
        || trimmed == ">"
        || trimmed.starts_with("> ")
        || trimmed == "›"
        || trimmed.starts_with("› ")
        || trimmed == "❯"
        || trimmed.starts_with("❯ ")
        || trimmed.starts_with("```")
        || trimmed.starts_with("$ ")
        || trimmed.starts_with("│")
}

/// Lines allowed below `╰───╯`: up to 3 lines of `omp`'s own status bar /
/// `⎋ Running <label>` footer while `tool_call` awaits confirmation.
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
        .rposition(|l| matches!(l.trim(), "No" | "❯ No" | "→ No"))?;
    let yes_off = below[..no_off]
        .iter()
        .rposition(|l| matches!(l.trim(), "Yes" | "❯ Yes" | "→ Yes"))?;
    if !all_blank(&below[yes_off + 1..no_off]) {
        return None;
    }
    let yes_sel = matches!(below[yes_off].trim(), "❯ Yes" | "→ Yes");
    let no_sel = matches!(below[no_off].trim(), "❯ No" | "→ No");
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

fn valid_hint(lines: &[&str]) -> bool {
    let flat = prompt::joined(&lines.join("\n"));
    let has_select = flat.contains("⏎ select") || flat.contains("enter select");
    let has_cancel =
        flat.contains("⎋ cancel") || flat.contains("esc cancel") || flat.contains("escape cancel");
    has_select && has_cancel
}

/// Locate a live, non-spoofed `omp` `ctx.ui.confirm` permission dialog on screen.
pub(crate) fn find_panel(lines: &[&str]) -> Option<Panel> {
    let end = lines.iter().rposition(|l| is_bottom_border(l))?;
    if !valid_footer(&lines[end + 1..]) {
        return None;
    }
    let top = lines[..end].iter().rposition(|l| is_top_border(l))?;
    let raw_inner = &lines[top + 1..end];
    if raw_inner.is_empty() {
        return None;
    }
    let inner: Vec<&str> = raw_inner
        .iter()
        .map(|l| strip_box_line(l))
        .collect::<Option<Vec<_>>>()?;
    let header_rel = prompt::phrase_line(&inner, "backlot permission:")?;
    if !all_blank(&inner[..header_rel]) {
        return None;
    }
    let below_header = &inner[header_rel + 1..];
    let (yes_off, yes_selected, no_off) = option_rows(below_header)?;
    if !valid_question(&inner[header_rel..header_rel + 1 + yes_off]) {
        return None;
    }
    if !valid_hint(&below_header[no_off + 1..]) {
        return None;
    }
    Some(Panel {
        start: top,
        body_start: top + 1,
        end,
        yes_line: top + 1 + header_rel + 1 + yes_off,
        yes_selected,
    })
}

/// Extract the command text inside `omp`'s live permission dialog.
pub(crate) fn detail(lines: &[&str]) -> Option<String> {
    let panel = find_panel(lines)?;
    let inner: Vec<&str> = lines[panel.body_start..panel.yes_line]
        .iter()
        .map(|l| strip_box_line(l))
        .collect::<Option<Vec<_>>>()?;
    let flat = prompt::joined(&inner.join(" "));
    let (before, after) = flat.split_once("backlot permission:")?;
    if !before.trim().is_empty() {
        return None;
    }
    let (cmd, trailing) = after.rsplit_once("Run this shell command?")?;
    if !trailing.trim().is_empty() {
        return None;
    }
    let mut cmd = cmd.trim().to_string();
    while cmd.contains("⏎ ⏎") {
        cmd = cmd.replace("⏎ ⏎", "⏎  ⏎");
    }
    let cmd = cmd.replace(" ⏎ ", "\n");
    (!cmd.is_empty()).then_some(cmd)
}

/// Whether `screen` ends with a live `omp` `backlot permission` dialog.
pub(crate) fn omp_permission_dialog(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    find_panel(&lines).is_some()
}

/// Whether the live `omp` permission dialog currently highlights `❯ Yes`.
pub(crate) fn yes_selected(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    find_panel(&lines).is_some_and(|p| p.yes_selected)
}
