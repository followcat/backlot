//! Quote-aware shell redirection pre-pass and token stripper for `hook_pi_deny`.

use crate::hook_pi_deny::try_copy_subst;
use crate::hook_pi_deny_cmds::{
    check_named_fd_text, is_named_fd_prefix, named_fd_hazard_prefix, validate_named_fd,
};
use crate::hook_pi_deny_heredocs::{
    copy_heredoc_bodies, copy_heredoc_spec, line_cont_leads_to_redir, read_balanced_subst,
    split_lc, starts_with_line_cont,
};

#[path = "hook_pi_deny_dup.rs"]
mod dup;
pub(crate) use dup::{has_bare_gt_amp_file_target, is_bare_gt_amp_fd_dup, is_dup_for_op};

pub(super) fn split_fd_op(t: &str) -> (&str, &str) {
    let n = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    (&t[..n], &t[n..])
}

pub(super) fn is_fd_dup_target(s: &str) -> bool {
    if s == "-" {
        return true;
    }
    let digits = s.strip_suffix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn is_standalone_write_redir(t: &str) -> bool {
    let (fd, op) = split_fd_op(t);
    matches!(op, ">" | ">>" | "<>" | ">|") || (fd.is_empty() && matches!(op, "&>" | "&>>"))
}

pub(super) fn split_redir(t: &str) -> Option<(bool, &str)> {
    let (fd, stripped) = split_fd_op(t);
    if fd.is_empty()
        && let Some(r) = stripped
            .strip_prefix("&>>")
            .or_else(|| stripped.strip_prefix("&>"))
    {
        return (!r.is_empty()).then_some((true, r));
    }
    if let Some(r) = stripped.strip_prefix(">&") {
        let dup = if fd.is_empty() {
            is_bare_gt_amp_fd_dup(r, true)
        } else {
            is_fd_dup_target(r)
        };
        return (!r.is_empty() && !dup).then_some((true, r));
    }
    if stripped.starts_with("<&") {
        return None;
    }
    for (op, write) in [
        (">>", true),
        ("<>", true),
        (">|", true),
        (">", true),
        ("<<<", false),
        ("<<-", false),
        ("<<", false),
        ("<", false),
    ] {
        if let Some(r) = stripped.strip_prefix(op) {
            return (!r.is_empty()).then_some((write, r));
        }
    }
    None
}

/// Strip redirection operators and their targets (plus heredoc specs) from a
/// lexed segment, returning `(cmd_tokens, here_strings)`. `raw` marks which
/// tokens were written without any quote or escape: a quoted `'<'` is an
/// argument, not an operator, so it stays in `cmd_tokens` for the operand
/// proof.
pub(super) fn strip_segment_redirs_raw(
    seg: &[String],
    raw: &[bool],
) -> Result<(Vec<String>, Vec<String>), &'static str> {
    strip_segment_redirs_with_subst(seg, &[], &[], raw)
        .map(|(cmd, here_strings, _, _, _)| (cmd, here_strings))
}

/// `(cmd_tokens, here_strings, cmd_subst, cmd_plain_assign, cmd_raw)` as
/// returned by `strip_segment_redirs_with_subst`.
pub(super) type StrippedWithSubst = (Vec<String>, Vec<String>, Vec<bool>, Vec<bool>, Vec<bool>);

/// Like `strip_segment_redirs_raw`, but also maps the segment's per-token
/// substitution, assignment and quote/escape flags onto the remaining
/// command tokens, so callers can refuse a program name the shell
/// synthesized and never mistake a quoted `'<'` for a redirection operator.
pub(super) fn strip_segment_redirs_with_subst(
    seg: &[String],
    subst: &[bool],
    plain_assign: &[bool],
    raw: &[bool],
) -> Result<StrippedWithSubst, &'static str> {
    let (mut cmd, mut here_strings, mut cmd_subst, mut cmd_plain, mut cmd_raw) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut i = 0usize;
    while i < seg.len() {
        let t = seg[i].as_str();
        if !raw.get(i).copied().unwrap_or(true) {
            // Quoted or escaped text is an ordinary argument, never an operator.
            push_token(
                t,
                subst,
                plain_assign,
                raw,
                &mut cmd,
                &mut cmd_subst,
                &mut cmd_plain,
                &mut cmd_raw,
                i,
            );
            i += 1;
            continue;
        }
        let (fd, op) = split_fd_op(t);
        if op == "<<<" {
            if let Some(hs) = seg.get(i + 1) {
                here_strings.push(hs.clone());
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(hs) = op.strip_prefix("<<<") {
            here_strings.push(hs.to_string());
            i += 1;
            continue;
        }
        if op.starts_with("<<") {
            i += 1;
            continue;
        }
        if matches!(op, ">&" | "<&")
            && seg
                .get(i + 1)
                .is_some_and(|n| is_dup_for_op(fd, op, n, raw.get(i + 1).copied().unwrap_or(true)))
        {
            i += 2;
            continue;
        }
        if let Some((base, r)) = op
            .strip_prefix(">&")
            .map(|r| (">&", r))
            .or_else(|| op.strip_prefix("<&").map(|r| ("<&", r)))
            && !r.is_empty()
            && is_dup_for_op(fd, base, r, true)
        {
            i += 1;
            continue;
        }
        if matches!(op, ">&" | "<&") {
            // `>&file` (no fd prefix) redirects both streams to a file; every
            // other non-fd target is an invalid duplication and stays refused.
            if seg.get(i + 1).is_some() {
                if !(op == ">&" && fd.is_empty()) {
                    return Err("unrecognized fd redirection");
                }
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if is_standalone_write_redir(t) || op == "<" {
            i += if seg.get(i + 1).is_some() { 2 } else { 1 };
            continue;
        }
        if split_redir(t).is_some() {
            i += 1;
            continue;
        }
        if op.starts_with("<&") || op.starts_with(">&") {
            return Err("unrecognized fd redirection");
        }
        push_token(
            t,
            subst,
            plain_assign,
            raw,
            &mut cmd,
            &mut cmd_subst,
            &mut cmd_plain,
            &mut cmd_raw,
            i,
        );
        i += 1;
    }
    Ok((cmd, here_strings, cmd_subst, cmd_plain, cmd_raw))
}

#[allow(clippy::too_many_arguments)]
fn push_token(
    token: &str,
    subst: &[bool],
    plain_assign: &[bool],
    raw: &[bool],
    cmd: &mut Vec<String>,
    cmd_subst: &mut Vec<bool>,
    cmd_plain: &mut Vec<bool>,
    cmd_raw: &mut Vec<bool>,
    i: usize,
) {
    cmd.push(token.to_string());
    cmd_subst.push(subst.get(i).copied().unwrap_or(false));
    cmd_plain.push(plain_assign.get(i).copied().unwrap_or(false));
    cmd_raw.push(raw.get(i).copied().unwrap_or(true));
}

struct RedirScan {
    out: String,
    has_word: bool,
    word_all_digits: bool,
    word_plain: bool,
    word_start: usize,
    expect_redir_target: bool,
    prev_pipe: bool,
    prev_amp: bool,
    pending_heredocs: Vec<(String, bool, bool)>,
}

impl RedirScan {
    fn clear_op(&mut self) {
        self.prev_pipe = false;
        self.prev_amp = false;
    }

    fn mark_complex_word(&mut self) {
        self.has_word = true;
        self.word_all_digits = false;
        self.word_plain = false;
    }

    fn reset_word(&mut self, expect_redir_target: bool) {
        self.has_word = false;
        self.word_all_digits = true;
        self.word_plain = true;
        self.word_start = self.out.len();
        self.expect_redir_target = expect_redir_target;
        self.clear_op();
    }

    fn named_fd(&self) -> bool {
        self.has_word
            && !self.expect_redir_target
            && is_named_fd_prefix(&self.out[self.word_start..])
    }
}

/// Split unquoted glued redirections (e.g. `echo x>.git/config`, `cat</etc/shadow`,
/// `bash<<<'env'`, `2>&1>out`, `>12>out`) before invoking
/// `split_shell_segments_checked`, while keeping quoted strings, escapes,
/// command/process substitutions, POSIX fd `io_number` prefixes (`2>out`)
/// and heredoc bodies intact. `>&`/`<&` are always separated from their target
/// (`2>&1` becomes `2>& 1`, `>&"file"` becomes `>& "file"`), so a quoted or
/// escaped target never turns the operator into a quoted argument.
pub(super) fn preprocess_redirs(cmd: &str) -> Result<String, &'static str> {
    let mut st = RedirScan {
        out: String::with_capacity(cmd.len() + 16),
        has_word: false,
        word_all_digits: true,
        word_plain: true,
        word_start: 0,
        expect_redir_target: false,
        prev_pipe: false,
        prev_amp: false,
        pending_heredocs: Vec::new(),
    };
    let mut chars = cmd.chars().peekable();
    let (mut in_single, mut in_double, mut escape) = (false, false, false);
    while let Some(c) = chars.next() {
        if in_single {
            st.out.push(c);
            if c == '\'' {
                in_single = false;
            }
            continue;
        }
        if escape {
            st.out.push(c);
            escape = false;
            if c != '\n' {
                st.mark_complex_word();
            }
            st.clear_op();
            continue;
        }
        let (prev_pipe, prev_amp) = (st.prev_pipe, st.prev_amp);
        st.clear_op();
        if matches!(c, '$' | '<' | '>') && starts_with_line_cont(&chars) {
            return Err("unparseable shell syntax");
        }
        if !in_double
            && ((matches!(c, '|' | '&')
                && split_lc(c, (c == '|' && prev_pipe) || (c == '&' && prev_amp), &chars))
                || (c == '\\' && st.word_all_digits && line_cont_leads_to_redir(&chars)))
        {
            return Err("unparseable shell syntax");
        }
        if (c == '$' && matches!(chars.peek(), Some(&'(' | &'{'))) || c == '`' {
            st.out.push(c);
            try_copy_subst(c, &mut chars, Some(&mut st.out), false, !in_double)?;
            st.mark_complex_word();
            continue;
        }
        if in_double {
            st.out.push(c);
            in_double = c != '"';
            escape = c == '\\';
            continue;
        }
        if c == '$' && chars.peek() == Some(&'\'') {
            return Err("unparseable shell syntax");
        }
        if c == '#' && !st.has_word {
            st.out.push('#');
            while let Some(&n) = chars.peek() {
                if n == '\n' {
                    break;
                }
                st.out.push(chars.next().unwrap_or_default());
            }
            continue;
        }
        if matches!(c, '<' | '>') && chars.peek() == Some(&'(') {
            chars.next();
            if st.has_word && (!st.word_all_digits || st.expect_redir_target) {
                st.out.push(' ');
            }
            st.out.push(c);
            st.out.push('(');
            st.out.push_str(&read_balanced_subst(&mut chars)?);
            st.out.push(')');
            st.mark_complex_word();
            st.expect_redir_target = false;
            continue;
        }
        if c == '|' && !prev_pipe && chars.peek() == Some(&'&') {
            chars.next();
            if st.has_word || st.out.ends_with(')') {
                st.out.push(' ');
            }
            st.out.push_str("2>&1 | ");
            st.reset_word(false);
            continue;
        }
        if c == '&' && !prev_amp && chars.peek() == Some(&'>') {
            chars.next();
            if st.has_word {
                st.out.push(' ');
            }
            st.out.push('>');
            if chars.peek() == Some(&'>') {
                chars.next();
                st.out.push('>');
            }
            sep_after(&mut st.out, chars.peek());
            st.reset_word(true);
            continue;
        }
        let word = if st.has_word {
            &st.out[st.word_start..]
        } else {
            ""
        };
        if named_fd_hazard_prefix(
            c,
            &chars,
            st.has_word,
            st.word_plain,
            st.expect_redir_target,
            word,
        ) {
            check_named_fd_text(word)?;
            return Err("disallowed named fd redirection");
        }
        if matches!(c, '<' | '>') {
            handle_redir_chars(c, &mut chars, &mut st)?;
            continue;
        }
        if !st.has_word
            && !matches!(c, '\'' | '"' | '\\' | ';' | '|' | '&' | '(' | ')')
            && !c.is_whitespace()
        {
            st.word_start = st.out.len();
            st.word_plain = true;
        }
        st.out.push(c);
        match c {
            '\'' => {
                in_single = true;
                st.mark_complex_word();
            }
            '"' => {
                in_double = true;
                st.mark_complex_word();
            }
            '\\' => {
                escape = true;
                st.word_plain = false;
            }
            '\n' => {
                copy_heredoc_bodies(&mut chars, &mut st.pending_heredocs, &mut st.out)?;
                st.reset_word(false);
            }
            ';' | '(' | ')' => {
                st.reset_word(false);
            }
            '|' => {
                st.reset_word(false);
                st.prev_pipe = true;
            }
            '&' => {
                st.reset_word(false);
                st.prev_amp = true;
            }
            _ if c.is_whitespace() => {
                st.reset_word(st.expect_redir_target && !st.has_word);
            }
            _ => {
                st.has_word = true;
                if !c.is_ascii_digit() {
                    st.word_all_digits = false;
                }
            }
        }
    }
    if escape || in_single || in_double || !st.pending_heredocs.is_empty() {
        return Err("unparseable shell syntax");
    }
    Ok(st.out)
}

fn sep_after(out: &mut String, peek: Option<&char>) {
    if let Some(&n) = peek
        && !n.is_whitespace()
        && !matches!(n, ';' | '&' | '|' | '(' | ')' | '<' | '>')
    {
        out.push(' ');
    }
}

fn handle_redir_chars(
    first: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    st: &mut RedirScan,
) -> Result<(), &'static str> {
    let named_fd = st.named_fd();
    let digit_fd = st.has_word && st.word_plain && st.word_all_digits && !st.expect_redir_target;
    if named_fd {
        validate_named_fd(&st.out[st.word_start..])?;
        st.out.truncate(st.word_start);
    } else if st.has_word && !digit_fd {
        st.out.push(' ');
    }
    if first == '<' && chars.peek() == Some(&'<') {
        chars.next();
        if chars.peek() == Some(&'<') {
            chars.next();
            st.out.push_str("<<<");
            sep_after(&mut st.out, chars.peek());
            st.reset_word(true);
            return Ok(());
        }
        st.out.push_str("<<");
        let spec = copy_heredoc_spec(chars, &mut st.out)?;
        st.pending_heredocs.push(spec);
        st.mark_complex_word();
        st.expect_redir_target = false;
        return Ok(());
    }
    st.out.push(first);
    let next = chars.peek().copied();
    if first == '>' && matches!(next, Some('>' | '|')) {
        chars.next();
        st.out.push(next.unwrap_or_default());
        sep_after(&mut st.out, chars.peek());
    } else if first == '<' && next == Some('>') {
        chars.next();
        st.out.push('>');
        sep_after(&mut st.out, chars.peek());
    } else if next == Some('&') {
        chars.next();
        st.out.push('&');
        // Keep the target a separate token even when quoted or glued:
        // otherwise `>&"0"` looks like one quoted argument and skips the
        // redirection proof in either guard layer.
        sep_after(&mut st.out, chars.peek());
    } else {
        sep_after(&mut st.out, chars.peek());
    }
    st.reset_word(true);
    Ok(())
}
