//! Command-specific hard-deny rules (`export`, `declare`, `compgen`, `tmux`, `backlot`).

use crate::guard_shell::{Unwrapped, unwrap_command};
use crate::guard_shell_lex::split_shell_segments_checked;
use crate::hook_pi_deny_paths::{has_server_indicator, is_env_assign};
use crate::hook_pi_deny_redirs::strip_segment_redirs_with_subst;

pub(super) fn is_shell_ident(s: &str) -> bool {
    let mut b = s.bytes();
    b.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub(super) fn is_named_fd_prefix(s: &str) -> bool {
    s.strip_prefix('{')
        .and_then(|r| r.strip_suffix('}'))
        .is_some_and(is_shell_ident)
}

pub(super) fn named_fd_hazard_prefix(
    c: char,
    chars: &std::iter::Peekable<std::str::Chars<'_>>,
    has_word: bool,
    word_plain: bool,
    expect_redir_target: bool,
    word: &str,
) -> bool {
    if expect_redir_target
        || !matches!(c, '[' | '\\')
        || !chars.clone().any(|x| matches!(x, '<' | '>'))
    {
        return false;
    }
    if c == '[' {
        return has_word && word_plain && word.strip_prefix('{').is_some_and(is_shell_ident);
    }
    let mut p = chars.clone();
    if crate::hook_pi_deny_heredocs::take_line_cont_body(&mut p) {
        while crate::hook_pi_deny_heredocs::take_line_cont(&mut p) {}
        return word.starts_with('{') || (!has_word && p.peek() == Some(&'{'));
    }
    false
}

pub(super) fn check_named_fd_text(text: &str) -> Result<(), &'static str> {
    if text.contains("BACKLOT_") {
        return Err("touches BACKLOT_* environment");
    }
    if has_server_indicator(text) {
        return Err("disallowed named fd redirection");
    }
    Ok(())
}

pub(super) fn validate_named_fd(raw_fd: &str) -> Result<(), &'static str> {
    check_named_fd_text(raw_fd)?;
    if raw_fd.contains('$') || ["`", "<(", ">("].iter().any(|pat| raw_fd.contains(pat)) {
        return Err("disallowed named fd redirection");
    }
    let parsed =
        split_shell_segments_checked(raw_fd).map_err(|_| "disallowed named fd redirection")?;
    parsed
        .segments
        .iter()
        .flatten()
        .try_for_each(|tok| check_named_fd_text(tok))
}

const BACKLOT_VALUE_FLAGS: &[&str] = &[
    "--studio",
    "--as",
    "--task",
    "--session",
    "--remote",
    "--server",
    "--via",
    "--person",
    "--decision",
    "--reason",
    "-s",
];

pub(super) fn inline_interp_snippets(args: &[String], base: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut i, mut seen_pos) = (0usize, false);
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if base == "deno" && !seen_pos && !a.starts_with('-') {
            seen_pos = true;
            if a == "eval" {
                let tail = args[i + 1..].join(" ");
                if !tail.is_empty() {
                    out.push(tail);
                }
                break;
            }
            i += 1;
            continue;
        }
        if a == "--eval" || (base == "node" && a == "--print") {
            let tail = args[i + 1..].join(" ");
            if !tail.is_empty() {
                out.push(tail);
            }
            break;
        }
        if let Some(code) = a.strip_prefix("--eval=").or_else(|| {
            (base == "node")
                .then(|| a.strip_prefix("--print="))
                .flatten()
        }) {
            if !code.is_empty() {
                out.push(code.to_string());
            }
            i += 1;
            continue;
        }
        if a == "-W" || a == "-X" {
            i += 2;
            continue;
        }
        if a.starts_with("-W") || a.starts_with("-X") {
            i += 1;
            continue;
        }
        if a.starts_with('-')
            && !a.starts_with("--")
            && let Some((idx, _)) = a[1..].char_indices().find(|&(_, ch)| {
                ch == 'c'
                    || ch == 'e'
                    || (base == "perl" && ch == 'E')
                    || (base == "node" && ch == 'p')
                    || (base == "php" && ch == 'r')
            })
        {
            let inline = &a[1 + idx + 1..];
            if !inline.is_empty() {
                out.push(inline.to_string());
            } else {
                let tail = args[i + 1..].join(" ");
                if !tail.is_empty() {
                    out.push(tail);
                }
                break;
            }
        }
        i += 1;
    }
    out
}

pub(super) fn check_export(args: &[String]) -> Result<(), &'static str> {
    let (mut has_p, mut non_flag, mut end_flags) = (false, false, false);
    for a in args {
        if !end_flags && a == "--" {
            end_flags = true;
        } else if !end_flags && a.starts_with('-') && !a.starts_with("--") {
            has_p |= a[1..].contains('p');
        } else {
            non_flag = true;
        }
    }
    if has_p || !non_flag {
        return Err("export exposes environment");
    }
    Ok(())
}

pub(super) fn check_declare(args: &[String]) -> Result<(), &'static str> {
    let (mut has_p, mut has_x, mut non_flag, mut end_flags) = (false, false, 0usize, false);
    for a in args {
        if !end_flags && a == "--" {
            end_flags = true;
        } else if !end_flags && a.starts_with('-') && !a.starts_with("--") {
            has_p |= a[1..].contains('p');
            has_x |= a[1..].contains('x');
        } else {
            non_flag += 1;
        }
    }
    (!(has_p || has_x || non_flag == 0))
        .then_some(())
        .ok_or("declare/typeset environment dump")
}

pub(super) fn check_compgen(args: &[String]) -> Result<(), &'static str> {
    let mut next_action = false;
    for a in args {
        if std::mem::take(&mut next_action) {
            if matches!(a.as_str(), "export" | "variable") {
                return Err("compgen exposes environment");
            }
            continue;
        }
        if a == "--" {
            break;
        }
        if a == "-Aexport" || a == "-Avariable" {
            return Err("compgen exposes environment");
        }
        if a.starts_with('-') && !a.starts_with("--") {
            let f = &a[1..];
            if f.contains('A') {
                next_action = true;
                if f.split('A')
                    .next()
                    .is_some_and(|p| p.contains('e') || p.contains('v'))
                {
                    return Err("compgen exposes environment");
                }
            } else if f.contains('e') || f.contains('v') {
                return Err("compgen exposes environment");
            }
        }
    }
    Ok(())
}

pub(super) fn check_tmux(args: &[String]) -> Result<(), &'static str> {
    crate::guard_tmux::refusal(args).map_or(Ok(()), Err)
}

pub(super) fn check_backlot(args: &[String], role: &str) -> Result<(), &'static str> {
    let (mut pos, mut has_as, mut person, mut i) = (Vec::new(), false, None, 0);
    while i < args.len() && args[i] != "--" {
        let a = args[i].as_str();
        if let Some((f, v)) = a.split_once('=') {
            has_as |= f == "--as";
            if f == "--person" {
                person = Some(v);
            }
        } else if BACKLOT_VALUE_FLAGS.contains(&a) {
            has_as |= a == "--as";
            if a == "--person" {
                person = args.get(i + 1).map(String::as_str);
            }
            i += 2;
            continue;
        } else if !a.starts_with('-') {
            pos.push(a);
        }
        i += 1;
    }
    let blocked = matches!(
        (pos.first().copied(), pos.get(1).copied()),
        (Some("card"), Some("apply" | "cancel"))
            | (Some("perms" | "permit"), Some("revoke"))
            | (
                Some("server"),
                Some("run" | "start" | "stop" | "adopt" | "service")
            )
            | (Some("machine"), Some("install"))
            | (Some("studio"), Some("member"))
            | (Some("hollywood"), Some("switch" | "setup"))
            | (Some("design"), Some("sign"))
    ) || (pos.first().copied() == Some("approve")
        && !(matches!(role, "producer" | "director") && !has_as && person != Some(role)));
    (!blocked)
        .then_some(())
        .ok_or("restricted backlot control command")
}

fn has_disallowed_prefix(prefix: &[String]) -> bool {
    prefix.iter().any(|tok| {
        let b = tok.rsplit('/').next().unwrap_or(tok);
        matches!(
            b,
            "env" | "printenv" | "systemd-run" | "hc" | "sudo" | "su" | "doas" | "pkexec"
        )
    })
}

/// Unwrap assignments, wrapper programs (`guard_shell::unwrap_command`), and
/// `builtin [--]`, failing closed if any unwrapped prefix is disallowed.
pub(super) fn unwrap_cmd_index(cmd: &[String]) -> Result<Option<usize>, &'static str> {
    unwrap_cmd_index_with_subst(cmd, &[])
}

/// Like `unwrap_cmd_index`, but a token with a substitution is live argv even
/// when it looks like `builtin` or a prefix keyword, so it is returned as the
/// program for `prefix_rule` to refuse instead of being skipped.
pub(super) fn unwrap_cmd_index_with_subst(
    cmd: &[String],
    subst: &[bool],
) -> Result<Option<usize>, &'static str> {
    let synthesized = |i: usize| subst.get(i).copied().unwrap_or(false);
    let mut i = 0usize;
    while i < cmd.len() {
        let rest = &cmd[i..];
        let step = match unwrap_command(rest, true, true) {
            Ok(Unwrapped::Program(n)) => n,
            Ok(Unwrapped::NonExecuting) => {
                return (!has_disallowed_prefix(cmd))
                    .then_some(None)
                    .ok_or("disallowed command");
            }
            Err(_) => return Err("disallowed command wrapper"),
        };
        i += step;
        if has_disallowed_prefix(&cmd[..i]) {
            return Err("disallowed command");
        }
        let Some(tok) = cmd.get(i) else {
            return Ok(None);
        };
        if matches!(
            tok.as_str(),
            "{" | "!" | "if" | "then" | "elif" | "else" | "do" | "while" | "until"
        ) {
            if synthesized(i) {
                return Ok(Some(i));
            }
            i += 1;
            continue;
        }
        if tok == "coproc" {
            if synthesized(i) {
                return Ok(Some(i));
            }
            i += 1;
            if cmd.get(i).is_some_and(|name| is_shell_ident(name))
                && cmd.get(i + 1).is_some_and(|next| {
                    matches!(
                        next.as_str(),
                        "{" | "if" | "while" | "until" | "for" | "case" | "select" | "[["
                    )
                })
            {
                i += 1;
            }
            continue;
        }
        if tok == "function" {
            // The keyword itself may be synthesized; check it before moving on
            // so a live substitution cannot hide the word the shell runs.
            if synthesized(i) {
                return Ok(Some(i));
            }
            i += 1;
            let Some(name) = cmd.get(i) else {
                return Ok(None);
            };
            if synthesized(i) {
                return Ok(Some(i));
            }
            if !name.is_empty() && compound_after(cmd, i) {
                i += 1;
            }
            continue;
        }
        if tok.rsplit('/').next().unwrap_or(tok) == "builtin" {
            if synthesized(i) {
                return Ok(Some(i));
            }
            i += 1;
            if cmd.get(i).map(String::as_str) == Some("--") {
                i += 1;
            }
            continue;
        }
        return Ok(Some(i));
    }
    Ok(None)
}

/// Bash accepts names outside the identifier set in `function NAME`; any
/// non-empty word followed by a compound body is unwrapped.
fn compound_after(cmd: &[String], i: usize) -> bool {
    cmd.get(i + 1).is_some_and(|next| {
        matches!(
            next.as_str(),
            "{" | "if" | "while" | "until" | "for" | "case" | "select" | "[["
        )
    })
}

pub(super) fn seg_program_base(
    seg: &[String],
    subst: &[bool],
    plain: &[bool],
    raw: &[bool],
) -> Option<String> {
    let (cmd, _, cmd_subst, _, _) = strip_segment_redirs_with_subst(seg, subst, plain, raw).ok()?;
    let idx = unwrap_cmd_index_with_subst(&cmd, &cmd_subst).ok()??;
    let tok = cmd.get(idx)?;
    Some(tok.rsplit('/').next().unwrap_or(tok).to_string())
}

pub(super) fn is_deliver_seg(seg: &[String], subst: &[bool], plain: &[bool], raw: &[bool]) -> bool {
    let Ok((cmd, _, _, _, _)) = strip_segment_redirs_with_subst(seg, subst, plain, raw) else {
        return false;
    };
    let mut saw_backlot = false;
    for tok in &cmd {
        if is_env_assign(tok) {
            continue;
        }
        let b = tok.rsplit('/').next().unwrap_or(tok);
        if !saw_backlot {
            saw_backlot = b == "backlot";
        } else if !b.starts_with('-') {
            return b == "deliver";
        }
    }
    false
}
