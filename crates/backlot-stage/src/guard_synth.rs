//! Shared shell-word synthesis refusal for the `agy` and `pi` guard layers.
//!
//! Finding C2B-07 rework: an unquoted variable, substitution or glob/brace
//! pattern expands after the guard has lexed the line, so a live word can
//! become a different program word or a wrapper operand. Both layers inspect
//! the whole unwrapped command prefix, not only the final program word.

use crate::guard_shell_lex::split_shell_segments_checked;
use crate::hook_pi_deny_redirs::{
    is_standalone_write_redir, preprocess_redirs, split_fd_op, split_redir,
};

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
    plain_assign: &[bool],
    program: Option<usize>,
    home_stable: bool,
) -> Option<&'static str> {
    let last = tokens.len().checked_sub(1)?;
    let end = program.map_or(last, |i| i.min(last));
    let mut seen_wrapper = false;
    for (i, tok) in tokens.iter().enumerate().take(end + 1) {
        let tok = tok.as_str();
        if !seen_wrapper && is_env_assignment(tok) && is_plain_assign(plain_assign, i) {
            // Only a lexically plain assignment word is exempt from field
            // splitting; an assignment after a wrapper is an operand, and a
            // substitution or quote before the `=` makes it one too.
            continue;
        }
        if subst.get(i).copied().unwrap_or(false) {
            // An expansion in this word becomes an argv element after the
            // guard lexed the line, including an assignment name or a prefix
            // keyword the unwrappers would otherwise skip.
            return Some(SYNTHESIZED_RULE);
        }
        if is_group_word(tok) {
            // A bare `{`/`}` is compound structure, not brace expansion, even
            // after a named `coproc` or a wrapper word.
            continue;
        }
        if !seen_wrapper && is_skipped_prefix_word(tok) {
            continue;
        }
        seen_wrapper = true;
        if tok.contains(['$', '`']) {
            if !is_safe_home_word(tok, home_stable) {
                return Some(SYNTHESIZED_RULE);
            }
            continue;
        }
        if tok.contains(['*', '?', '[', ']', '{', '}', '~']) {
            return Some(SYNTHESIZED_RULE);
        }
    }
    None
}

fn is_plain_assign(plain_assign: &[bool], i: usize) -> bool {
    plain_assign.get(i).copied().unwrap_or(false)
}

/// Whether every `HOME` mention in the command line is a `$HOME` or
/// `${HOME}` expansion. An assignment (`HOME=`, `HOME+=`), a quoted splice,
/// a line continuation, an `export`/`unset`/`read`/`printf -v` target or any
/// bare mention could make the shell expand another value, so a `$HOME/...`
/// prefix is then not trusted (fail-closed). The lexer removes quotes and
/// line continuations, so `'HO'ME=` and `H\<newline>OME=` are seen as the
/// assignments they are.
pub(crate) fn home_stable(cmd: &str) -> bool {
    home_stable_depth(cmd, 0)
}

fn home_stable_depth(cmd: &str, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let Ok(preprocessed) = preprocess_redirs(cmd) else {
        return false;
    };
    let Ok(parsed) = split_shell_segments_checked(&preprocessed) else {
        return false;
    };
    if !parsed
        .segments
        .iter()
        .flatten()
        .all(|tok| home_token_stable(tok))
    {
        return false;
    }
    parsed
        .nested
        .iter()
        .all(|nest| home_stable_depth(nest, depth + 1))
}

fn home_token_stable(tok: &str) -> bool {
    let base = tok.rsplit('/').next().unwrap_or(tok);
    if is_mutating_builtin(base) {
        return false;
    }
    if let Some((name, _)) = tok.split_once('=')
        && name.strip_suffix('+').unwrap_or(name) == "HOME"
    {
        return false;
    }
    let mut rest = tok;
    while let Some(pos) = rest.find("HOME") {
        let head = &rest[..pos];
        if !(head.ends_with('$') || head.ends_with("${")) {
            return false;
        }
        rest = &rest[pos + "HOME".len()..];
    }
    true
}

/// Builtins that can write a variable other than by a literal `HOME=` word:
/// quote splicing, indirect names (`"$a$b"`), `read`, `printf -v`, `eval` or
/// sourced code. A line that names any of them no longer trusts `$HOME`
/// (fail-closed: a token in argument position counts too).
fn is_mutating_builtin(base: &str) -> bool {
    matches!(
        base,
        "export"
            | "declare"
            | "typeset"
            | "local"
            | "readonly"
            | "unset"
            | "read"
            | "printf"
            | "eval"
            | "alias"
            | "source"
            | "."
            | "mapfile"
            | "readarray"
            | "getopts"
    )
}

/// Words the unwrapper treats as structure and that carry no expansion.
fn is_skipped_prefix_word(tok: &str) -> bool {
    PREFIX_KEYWORDS.contains(&tok) || matches!(tok, "[" | "[[") || is_literal_brace_word(tok)
}

fn is_group_word(tok: &str) -> bool {
    matches!(tok, "{" | "}" | "[" | "[[" | "]")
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
    // A bare `$HOME` or `$HOME/` expansion has no literal base name: after
    // `unset HOME` it becomes no word or a directory argument, shifting the
    // real program past the unwrapper. Only a literal base name is trusted.
    rest.starts_with('/')
        && !rest.ends_with('/')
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
pub(crate) fn skip_prefix_noise(seg: &[String], subst: &[bool], raw: &[bool]) -> usize {
    let mut i = 0usize;
    while i < seg.len() {
        if subst.get(i).copied().unwrap_or(false) {
            // A synthesized keyword or `builtin` is live argv, not structure.
            break;
        }
        let tok = seg[i].as_str();
        if tok == "builtin" {
            i += 1;
            if seg.get(i).map(String::as_str) == Some("--") {
                i += 1;
            }
            continue;
        }
        if tok == "coproc" {
            i += 1;
            if named_compound(seg, i) {
                i += 1;
            }
            continue;
        }
        if tok == "function" {
            i += 1;
            if !subst.get(i).copied().unwrap_or(false) && function_compound(seg, i) {
                i += 1;
            }
            continue;
        }
        if PREFIX_KEYWORDS.contains(&tok) {
            i += 1;
            continue;
        }
        let redir = leading_redir_len(seg, raw, i);
        if redir > 0 {
            i += redir;
            continue;
        }
        break;
    }
    i
}

/// True when `seg[i]` names a compound command and `seg[i + 1]` starts its body.
fn named_compound(seg: &[String], i: usize) -> bool {
    seg.get(i).is_some_and(|name| is_shell_ident(name)) && compound_follows(seg, i)
}

/// Bash accepts names outside the identifier set in `function NAME`, so any
/// non-empty word followed by a compound body is unwrapped.
fn function_compound(seg: &[String], i: usize) -> bool {
    seg.get(i).is_some_and(|name| !name.is_empty()) && compound_follows(seg, i)
}

fn compound_follows(seg: &[String], i: usize) -> bool {
    seg.get(i + 1).is_some_and(|next| {
        matches!(
            next.as_str(),
            "{" | "if" | "while" | "until" | "for" | "case" | "select" | "[[" | "("
        )
    })
}

fn is_shell_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Words consumed by a leading redirection: the operator and its target when
/// they are separate, or the one word that already carries both.
fn leading_redir_len(seg: &[String], raw: &[bool], i: usize) -> usize {
    if !raw.get(i).copied().unwrap_or(true) {
        // A quoted or escaped `'<'` is an argument, not an operator.
        return 0;
    }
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
