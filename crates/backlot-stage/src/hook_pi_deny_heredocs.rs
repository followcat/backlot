//! Heredoc spec/body and balanced substitution scanners for `hook_pi_deny_redirs`.

pub(super) fn copy_heredoc_spec(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> Result<(String, bool, bool), &'static str> {
    let strip_tabs = chars.peek() == Some(&'-');
    if strip_tabs {
        chars.next();
        out.push('-');
    }
    while chars.peek().is_some_and(|&n| n == ' ' || n == '\t') {
        out.push(chars.next().unwrap_or_default());
    }
    let (mut delim, mut in_s, mut in_d, mut esc, mut quoted) =
        (String::new(), false, false, false, false);
    while let Some(&nc) = chars.peek() {
        if esc {
            chars.next();
            out.push(nc);
            delim.push(nc);
            esc = false;
            continue;
        }
        if in_s {
            chars.next();
            out.push(nc);
            if nc == '\'' {
                in_s = false;
            } else {
                delim.push(nc);
            }
            continue;
        }
        if in_d {
            chars.next();
            out.push(nc);
            match nc {
                '"' => in_d = false,
                '\\' => esc = true,
                _ => delim.push(nc),
            }
            continue;
        }
        if nc.is_whitespace() || matches!(nc, ';' | '&' | '|' | '(' | ')' | '<' | '>') {
            break;
        }
        chars.next();
        out.push(nc);
        match nc {
            '\'' => {
                in_s = true;
                quoted = true;
            }
            '"' => {
                in_d = true;
                quoted = true;
            }
            '\\' => {
                esc = true;
                quoted = true;
            }
            _ => delim.push(nc),
        }
    }
    if esc || in_s || in_d || delim.is_empty() {
        return Err("unparseable shell syntax");
    }
    Ok((delim, strip_tabs, quoted))
}

fn validate_unquoted_heredoc(body: &str) -> Result<(), &'static str> {
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == '$' && starts_with_line_cont(&chars) {
            return Err("unparseable shell syntax");
        } else if c == '$' && chars.peek() == Some(&'(') {
            chars.next();
            read_balanced_subst(&mut chars)?;
        } else if c == '`' {
            read_balanced_backtick(&mut chars)?;
        }
    }
    Ok(())
}

/// Consumes `\n`, `\r\n`, or bare `\r` immediately following an unescaped `\`.
pub(super) fn take_line_cont_body(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    match chars.peek() {
        Some('\n') => {
            chars.next();
            true
        }
        Some('\r') => {
            chars.next();
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            true
        }
        _ => false,
    }
}

/// Consumes one `\<LF>`, `\<CR><LF>`, or bare `\<CR>` continuation.
pub(super) fn take_line_cont(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    let mut p = chars.clone();
    if p.next() != Some('\\') || !take_line_cont_body(&mut p) {
        return false;
    }
    *chars = p;
    true
}

/// True when `chars` starts with a `\` followed by `\n` or `\r`.
pub(super) fn starts_with_line_cont(chars: &std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    let mut p = chars.clone();
    take_line_cont(&mut p)
}

/// True when `chars` (just after `\`) continues across lines/digits directly into `<` or `>`.
pub(super) fn line_cont_leads_to_redir(chars: &std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    let mut p = chars.clone();
    if !take_line_cont_body(&mut p) {
        return false;
    }
    loop {
        if take_line_cont(&mut p) {
            continue;
        }
        if matches!(p.peek(), Some(d) if d.is_ascii_digit()) {
            p.next();
            continue;
        }
        break;
    }
    matches!(p.peek(), Some('<' | '>'))
}

pub(super) fn split_lc(
    c: char,
    prev_same: bool,
    chars: &std::iter::Peekable<std::str::Chars<'_>>,
) -> bool {
    let mut p = chars.clone();
    let mut saw = false;
    while take_line_cont(&mut p) {
        saw = true;
    }
    if !saw {
        return false;
    }
    match c {
        '|' => !prev_same && matches!(p.peek(), Some('&' | '|')),
        '&' => !prev_same && matches!(p.peek(), Some('>' | '&')),
        _ => false,
    }
}

pub(super) fn copy_heredoc_bodies(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    pending: &mut Vec<(String, bool, bool)>,
    out: &mut String,
) -> Result<(), &'static str> {
    for (delim, strip_tabs, quoted) in pending.drain(..) {
        let mut line = String::new();
        let mut body = String::new();
        let mut closed = false;
        for c in chars.by_ref() {
            out.push(c);
            if c == '\n' {
                let cmp = if strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                if cmp == delim {
                    closed = true;
                    break;
                }
                if !quoted {
                    body.push_str(&line);
                    body.push('\n');
                }
                line.clear();
            } else {
                line.push(c);
            }
        }
        if !closed {
            let cmp = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line.as_str()
            };
            if cmp != delim {
                return Err("unparseable shell syntax");
            }
        }
        if !quoted {
            validate_unquoted_heredoc(&body)?;
        }
    }
    Ok(())
}

fn flush_subst_word(word: &mut Option<String>) -> Result<(), &'static str> {
    if word.take().as_deref() == Some("case") {
        return Err("unparseable shell syntax");
    }
    *word = Some(String::new());
    Ok(())
}

pub(super) fn read_balanced_subst(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<String, &'static str> {
    let (mut depth, mut out) = (1usize, String::new());
    let (mut in_s, mut in_d, mut esc) = (false, false, false);
    let mut at_word_start = true;
    let mut word = Some(String::new());
    while let Some(c) = chars.next() {
        if esc {
            if matches!(c, '\n' | '\r') {
                return Err("unparseable shell syntax");
            }
            esc = false;
            out.push(c);
            continue;
        }
        if in_s {
            if c == '\'' {
                in_s = false;
            }
            out.push(c);
            continue;
        }
        if (c == '$' && matches!(chars.peek(), Some(&'(' | &'{')))
            || c == '`'
            || (!in_d && matches!(c, '<' | '>') && chars.peek() == Some(&'('))
        {
            let sub_start = out.len();
            let check_paren = (c == '$' && chars.peek() == Some(&'{')) || c == '`';
            out.push(c);
            crate::hook_pi_deny::try_copy_subst(c, chars, Some(&mut out), !in_d, !in_d)?;
            if check_paren
                && (out[sub_start..].contains(')')
                    || out[sub_start..].contains("$'")
                    || (in_d && out[sub_start..].contains('\'')))
            {
                return Err("unparseable shell syntax");
            }
            word = None;
            at_word_start = false;
            continue;
        }
        if in_d {
            match c {
                '"' => in_d = false,
                '\\' => esc = true,
                _ => {}
            }
            out.push(c);
            continue;
        }
        if c == '$' && chars.peek() == Some(&'\'') {
            chars.next();
            out.push_str("$'");
            let mut aesc = false;
            let mut closed = false;
            for ch in chars.by_ref() {
                out.push(ch);
                if aesc {
                    aesc = false;
                    if matches!(ch, ')' | '(' | '\'' | '"' | '#') {
                        return Err("unparseable shell syntax");
                    }
                    continue;
                }
                match ch {
                    '\\' => aesc = true,
                    '\'' => {
                        closed = true;
                        break;
                    }
                    ')' | '(' | '"' | '#' => return Err("unparseable shell syntax"),
                    _ => {}
                }
            }
            if !closed {
                return Err("unparseable shell syntax");
            }
            word = None;
            at_word_start = false;
            continue;
        }
        if at_word_start && c == '#' {
            return Err("unparseable shell syntax");
        }
        if c == '<' && chars.peek() == Some(&'<') {
            chars.next();
            if chars.peek() != Some(&'<') {
                return Err("unparseable shell syntax");
            }
            chars.next();
            if chars.peek() == Some(&'<') {
                return Err("unparseable shell syntax");
            }
            flush_subst_word(&mut word)?;
            out.push_str("<<<");
            word = None;
            at_word_start = false;
            continue;
        }
        match c {
            '\'' => {
                in_s = true;
                word = None;
                at_word_start = false;
            }
            '"' => {
                in_d = true;
                word = None;
                at_word_start = false;
            }
            '\\' => {
                esc = true;
                word = None;
                at_word_start = false;
            }
            '(' => {
                depth += 1;
                flush_subst_word(&mut word)?;
                at_word_start = true;
            }
            ')' => {
                flush_subst_word(&mut word)?;
                depth -= 1;
                if depth == 0 {
                    return Ok(out);
                }
                at_word_start = true;
            }
            '\n' | ';' | '|' | '&' => {
                flush_subst_word(&mut word)?;
                at_word_start = true;
            }
            _ if c.is_whitespace() => {
                flush_subst_word(&mut word)?;
                at_word_start = true;
            }
            '<' | '>' => {
                flush_subst_word(&mut word)?;
                word = None;
                at_word_start = false;
            }
            _ => {
                if let Some(w) = word.as_mut() {
                    w.push(c);
                }
                at_word_start = false;
            }
        }
        out.push(c);
    }
    Err("unparseable shell syntax")
}

pub(super) fn read_balanced_backtick(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<String, &'static str> {
    let mut out = String::new();
    for c in chars.by_ref() {
        match c {
            // Backslashes inside legacy backticks run a pre-reduction pass in bash before
            // inner lexing (`\\` -> `\`, `\<LF>` elided, `\$`/`\"`/`\`` unescaped), so fail closed.
            '\\' => return Err("unparseable shell syntax"),
            '`' => return Ok(out),
            _ => out.push(c),
        }
    }
    Err("unparseable shell syntax")
}
