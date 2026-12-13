//! Shared shell-word synthesis refusal for the `agy` and `pi` guard layers.
//!
//! Finding C2B-07 rework: an unquoted variable, substitution or glob/brace
//! pattern expands after the guard has lexed the line, so a live word can
//! become a different program word or a wrapper operand. Both layers inspect
//! the whole unwrapped command prefix, not only the final program word.

use crate::hook_pi_deny_redirs::{is_standalone_write_redir, split_fd_op, split_redir};

/// Rule reported when a prefix word can become a different command.
pub(crate) const SYNTHESIZED_RULE: &str = "synthesized command name";

/// Words the unwrappers treat as structure, not as a program.
const PREFIX_KEYWORDS: &[&str] = &[
    "{", "}", "!", "if", "then", "elif", "else", "do", "while", "until", "coproc", "builtin",
];

/// Refuse when any token up to and including `program` can synthesize a name.
/// `program` is `None` when the unwrapper found no program word, for example a
/// wrapper whose only operand is a substitution. `home_stable` is the line-wide
/// check that `HOME` is never assigned, so only an unmutated `$HOME/...`
/// prefix is trusted.
pub(crate) fn prefix_rule(
    tokens: &[String],
    subst: &[bool],
    program: Option<usize>,
    home_stable: bool,
) -> Option<&'static str> {
    let last = tokens.len().checked_sub(1)?;
    let end = program.map_or(last, |i| i.min(last));
    let mut seen_wrapper = false;
    for (i, tok) in tokens.iter().enumerate().take(end + 1) {
        let tok = tok.as_str();
        if is_skipped_prefix_word(tok) {
            continue;
        }
        if is_env_assignment(tok) && !seen_wrapper {
            // A shell assignment word undergoes no field splitting or pathname
            // expansion, so its value cannot become a program word. After a
            // wrapper token, the same shape is an operand the shell does split.
            continue;
        }
        seen_wrapper = true;
        if subst.get(i).copied().unwrap_or(false) {
            return Some(SYNTHESIZED_RULE);
        }
        if tok.contains(['$', '`']) {
            if !is_safe_home_word(tok, home_stable) {
                return Some(SYNTHESIZED_RULE);
            }
            continue;
        }
        if tok.contains(['*', '?', '[', ']', '{', '}']) {
            return Some(SYNTHESIZED_RULE);
        }
    }
    None
}

/// Whether every `HOME` mention in the raw command line is a `$HOME` or
/// `${HOME}` expansion. An assignment (`HOME=`, `HOME+=`), an `export`/`unset`
/// `/read`/`printf -v` target or any bare mention could make the shell expand
/// another value, so a `$HOME/...` prefix is then not trusted (fail-closed).
pub(crate) fn home_stable(cmd: &str) -> bool {
    for word in cmd
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>'))
    {
        let word = word.trim_matches(['"', '\'']);
        let Some((name, _)) = word.split_once('=') else {
            continue;
        };
        if name.strip_suffix('+').unwrap_or(name) == "HOME" {
            return false;
        }
    }
    let mut rest = cmd;
    while let Some(pos) = rest.find("HOME") {
        let head = &rest[..pos];
        if !(head.ends_with('$') || head.ends_with("${")) {
            return false;
        }
        rest = &rest[pos + "HOME".len()..];
    }
    true
}

/// Words the unwrapper treats as structure and that carry no expansion.
fn is_skipped_prefix_word(tok: &str) -> bool {
    PREFIX_KEYWORDS.contains(&tok) || matches!(tok, "[" | "[[") || is_literal_brace_word(tok)
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((name, _)) = tok.split_once('=') else {
        return false;
    };
    is_env_name(name.strip_suffix('+').unwrap_or(name))
}

/// A quoted `{name}` word, such as a named-fd text argument, carries no brace
/// range or sequence, so the shell cannot expand it into another word.
fn is_literal_brace_word(tok: &str) -> bool {
    let Some(inner) = tok
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return false;
    };
    !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A `$HOME/` or `${HOME}/` prefix keeps a literal base name (the pinned
/// `$HOME/.cargo/bin/cargo`), including as a wrapper operand value. It is only
/// trusted while the line never mutates `HOME`; any other expansion or wildcard
/// in that word is refused.
fn is_safe_home_word(tok: &str, home_stable: bool) -> bool {
    if !home_stable {
        return false;
    }
    let (name, value) = tok.split_once('=').unwrap_or(("", tok));
    let value = if is_env_name(name.strip_suffix('+').unwrap_or(name)) {
        value
    } else {
        tok
    };
    let rest = match value.strip_prefix("${HOME}") {
        Some(rest) => rest,
        None => match value.strip_prefix("$HOME") {
            Some(rest) => rest,
            None => return false,
        },
    };
    (rest.is_empty() || rest.starts_with('/'))
        && !rest.contains(['$', '`', '*', '?', '[', ']', '{', '}'])
}

fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Index of the first program word after leading keywords and redirections.
/// The `pi` layer already strips these; `agy` needs the same program word so
/// `</dev/null tmux …`, `! tmux …` and `{ tmux …; }` cannot evade the rules.
pub(crate) fn skip_prefix_noise(seg: &[String]) -> usize {
    let mut i = 0usize;
    while i < seg.len() {
        let tok = seg[i].as_str();
        if tok == "builtin" {
            i += 1;
            if seg.get(i).map(String::as_str) == Some("--") {
                i += 1;
            }
            continue;
        }
        if PREFIX_KEYWORDS.contains(&tok) {
            i += 1;
            continue;
        }
        let redir = leading_redir_len(seg, i);
        if redir > 0 {
            i += redir;
            continue;
        }
        break;
    }
    i
}

/// Words consumed by a leading redirection: the operator and its target when
/// they are separate, or the one word that already carries both.
fn leading_redir_len(seg: &[String], i: usize) -> usize {
    let tok = seg[i].as_str();
    let (_, op) = split_fd_op(tok);
    if op.is_empty() {
        return 0;
    }
    let has_target = seg.get(i + 1).is_some();
    if op.starts_with("<<") {
        return if matches!(op, "<<" | "<<<") && has_target {
            2
        } else {
            1
        };
    }
    if op.starts_with(">&") || op.starts_with("<&") {
        return if op.len() > 2 {
            1
        } else if has_target {
            2
        } else {
            1
        };
    }
    if is_standalone_write_redir(tok) {
        return if has_target { 2 } else { 1 };
    }
    if split_redir(tok).is_some() {
        return 1;
    }
    if matches!(op, "<" | ">" | ">>" | ">|" | "<>") {
        return if has_target { 2 } else { 1 };
    }
    0
}
