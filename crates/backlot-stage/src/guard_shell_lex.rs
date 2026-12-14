//! Shell segment lexing with quote/escape validation and command-substitution
//! extraction for `guard_shell.rs`.

pub(crate) struct Heredoc {
    pub seg_idx: usize,
    pub pipe_id: usize,
    pub body: String,
    /// The delimiter was quoted (`<<'EOF'`, `<<"EOF"`, `<<\EOF`), so the
    /// shell expands nothing in the body and the literal text executes.
    pub quoted: bool,
}

struct PendingHeredoc {
    seg_idx: usize,
    pipe_id: usize,
    delim: String,
    quoted: bool,
    strip_tabs: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SegSep {
    And,
    Pipe,
    Other,
}

pub(crate) struct ParsedLine {
    pub segments: Vec<Vec<String>>,
    /// Per segment, per argument: true when a `$(...)`, `<(...)`, `>(...)`
    /// or backtick substitution contributed to that argument. The shell
    /// expands those after the guard has lexed the line, so a literal token
    /// list can hide a separator, a format opener or a program name.
    pub subst: Vec<Vec<bool>>,
    /// Per segment, per argument: true when the token is shaped like a
    /// `NAME=value` assignment and no substitution, quote or non-newline
    /// escape appeared before the `=`. Only such a token is lexically an
    /// assignment word the shell never field-splits; an expansion before the
    /// `=` makes it an operand.
    pub plain_assign: Vec<Vec<bool>>,
    /// Per segment, per argument: true when no quote or non-newline backslash
    /// escape contributed to the token. A quoted `'<'` is an argument even
    /// though its text is `"<"`, so the redirection strippers consult this
    /// before treating a token as an operator.
    pub raw: Vec<Vec<bool>>,
    /// Separator directly joining `segments[i]` to `segments[i + 1]`.
    pub seps: Vec<SegSep>,
    /// True if any unquoted `(` or `)` grouping token appeared.
    pub has_group: bool,
    /// A single `&` separator appeared — shell backgrounding.
    pub backgrounded: bool,
    pub pipe_ids: Vec<usize>,
    pub nested: Vec<String>,
    /// Index into `segments` of the segment that owns each `nested` entry.
    pub nested_seg_idx: Vec<usize>,
    pub heredocs: Vec<Heredoc>,
}

fn is_redir_amp_prefix(word: &str) -> bool {
    let Some(prefix) = word.strip_suffix('>').or_else(|| word.strip_suffix('<')) else {
        return false;
    };
    prefix.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn split_shell_segments_checked(line: &str) -> Result<ParsedLine, &'static str> {
    let mut segs = Vec::new();
    let mut subst = Vec::new();
    let mut seps = Vec::new();
    let mut pending_sep: Option<SegSep> = None;
    let mut has_group = false;
    let mut pipe_ids = Vec::new();
    let mut nested = Vec::new();
    let mut nested_seg_idx = Vec::new();
    let mut backgrounded = false;
    let mut heredocs = Vec::new();
    let mut pending_heredocs = Vec::new();
    let mut seg = Vec::new();
    let mut seg_subst = Vec::new();
    let mut seg_plain = Vec::new();
    let mut seg_raw = Vec::new();
    let mut plain_assign = Vec::new();
    let mut raw = Vec::new();
    let mut pipe_id = 0usize;
    let mut word = String::new();
    let mut word_subst = false;
    let mut word_plain = true;
    let mut word_raw = true;
    let mut has_word = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    let mut chars = line.chars().peekable();

    let flush_word = |seg: &mut Vec<String>,
                      word: &mut String,
                      has_word: &mut bool,
                      word_subst: &mut bool,
                      seg_subst: &mut Vec<bool>,
                      word_plain: &mut bool,
                      seg_plain: &mut Vec<bool>,
                      word_raw: &mut bool,
                      seg_raw: &mut Vec<bool>| {
        if *has_word {
            seg.push(std::mem::take(word));
            seg_subst.push(std::mem::take(word_subst));
            seg_plain.push(*word_plain);
            seg_raw.push(*word_raw);
            *word_plain = true;
            *word_raw = true;
            *has_word = false;
        }
    };
    let flush_seg = |segs: &mut Vec<Vec<String>>,
                     subst: &mut Vec<Vec<bool>>,
                     seps: &mut Vec<SegSep>,
                     pending_sep: &mut Option<SegSep>,
                     pipe_ids: &mut Vec<usize>,
                     seg: &mut Vec<String>,
                     seg_subst: &mut Vec<bool>,
                     seg_plain: &mut Vec<bool>,
                     seg_raw: &mut Vec<bool>,
                     plain_assign: &mut Vec<Vec<bool>>,
                     raw: &mut Vec<Vec<bool>>,
                     pid: usize| {
        if !seg.is_empty() {
            if !segs.is_empty() {
                seps.push(pending_sep.unwrap_or(SegSep::Other));
            }
            *pending_sep = None;
            segs.push(std::mem::take(seg));
            subst.push(std::mem::take(seg_subst));
            plain_assign.push(std::mem::take(seg_plain));
            raw.push(std::mem::take(seg_raw));
            pipe_ids.push(pid);
        }
    };
    let note_sep = |pending_sep: &mut Option<SegSep>, sep: SegSep| {
        *pending_sep = Some(match *pending_sep {
            None => sep,
            Some(_) => SegSep::Other,
        });
    };

    while let Some(c) = chars.next() {
        if escape {
            escape = false;
            if c != '\n' {
                let had_eq = word.contains('=');
                word.push(c);
                has_word = true;
                word_raw = false;
                if !had_eq {
                    word_plain = false;
                }
            }
            continue;
        }
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                word.push(c);
                has_word = true;
            }
            continue;
        }
        if c == '$' && chars.peek() == Some(&'(') {
            chars.next();
            let sub = read_cmd_subst(&mut chars)?;
            nested.push(sub);
            nested_seg_idx.push(segs.len());
            word_subst = true;
            if !word.contains('=') {
                word_plain = false;
            }
            has_word = true;
            continue;
        }
        if c == '`' {
            let sub = read_backtick(&mut chars)?;
            nested.push(sub);
            nested_seg_idx.push(segs.len());
            word_subst = true;
            if !word.contains('=') {
                word_plain = false;
            }
            has_word = true;
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => escape = true,
                _ => {
                    word.push(c);
                    has_word = true;
                }
            }
            continue;
        }
        if c == '$' && chars.peek() == Some(&'\'') {
            return Err("unparseable shell syntax");
        }
        if matches!(c, '<' | '>') && chars.peek() == Some(&'(') {
            chars.next();
            let sub = read_cmd_subst(&mut chars)?;
            nested.push(sub);
            nested_seg_idx.push(segs.len());
            word_subst = true;
            if !word.contains('=') {
                word_plain = false;
            }
            has_word = true;
            continue;
        }
        if c == '<' && chars.peek() == Some(&'<') {
            chars.next();
            if chars.peek() == Some(&'<') {
                chars.next();
                word.push_str("<<<");
                has_word = true;
            } else {
                if has_word && !word.chars().all(|d| d.is_ascii_digit()) {
                    flush_word(
                        &mut seg,
                        &mut word,
                        &mut has_word,
                        &mut word_subst,
                        &mut seg_subst,
                        &mut word_plain,
                        &mut seg_plain,
                        &mut word_raw,
                        &mut seg_raw,
                    );
                }
                let (strip_tabs, delim, quoted) = read_heredoc_spec(&mut chars)?;
                word.push_str(if strip_tabs { "<<-" } else { "<<" });
                word.push_str(&delim);
                has_word = true;
                pending_heredocs.push(PendingHeredoc {
                    seg_idx: segs.len(),
                    pipe_id,
                    delim,
                    quoted,
                    strip_tabs,
                });
            }
            continue;
        }
        match c {
            '#' if !has_word => {
                while chars.peek().is_some_and(|&n| n != '\n') {
                    chars.next();
                }
            }
            '\'' => {
                in_single = true;
                has_word = true;
                word_raw = false;
                if !word.contains('=') {
                    word_plain = false;
                }
            }
            '"' => {
                in_double = true;
                has_word = true;
                word_raw = false;
                if !word.contains('=') {
                    word_plain = false;
                }
            }
            '\\' => escape = true,
            '\n' => {
                flush_word(
                    &mut seg,
                    &mut word,
                    &mut has_word,
                    &mut word_subst,
                    &mut seg_subst,
                    &mut word_plain,
                    &mut seg_plain,
                    &mut word_raw,
                    &mut seg_raw,
                );
                flush_seg(
                    &mut segs,
                    &mut subst,
                    &mut seps,
                    &mut pending_sep,
                    &mut pipe_ids,
                    &mut seg,
                    &mut seg_subst,
                    &mut seg_plain,
                    &mut seg_raw,
                    &mut plain_assign,
                    &mut raw,
                    pipe_id,
                );
                note_sep(&mut pending_sep, SegSep::Other);
                pipe_id += 1;
                if !pending_heredocs.is_empty() {
                    consume_heredocs(
                        &mut chars,
                        &mut pending_heredocs,
                        &mut heredocs,
                        &mut nested,
                        &mut nested_seg_idx,
                    )?;
                }
            }
            ';' => {
                flush_word(
                    &mut seg,
                    &mut word,
                    &mut has_word,
                    &mut word_subst,
                    &mut seg_subst,
                    &mut word_plain,
                    &mut seg_plain,
                    &mut word_raw,
                    &mut seg_raw,
                );
                flush_seg(
                    &mut segs,
                    &mut subst,
                    &mut seps,
                    &mut pending_sep,
                    &mut pipe_ids,
                    &mut seg,
                    &mut seg_subst,
                    &mut seg_plain,
                    &mut seg_raw,
                    &mut plain_assign,
                    &mut raw,
                    pipe_id,
                );
                note_sep(&mut pending_sep, SegSep::Other);
                pipe_id += 1;
            }
            '(' | ')' => {
                has_group = true;
                flush_word(
                    &mut seg,
                    &mut word,
                    &mut has_word,
                    &mut word_subst,
                    &mut seg_subst,
                    &mut word_plain,
                    &mut seg_plain,
                    &mut word_raw,
                    &mut seg_raw,
                );
                flush_seg(
                    &mut segs,
                    &mut subst,
                    &mut seps,
                    &mut pending_sep,
                    &mut pipe_ids,
                    &mut seg,
                    &mut seg_subst,
                    &mut seg_plain,
                    &mut seg_raw,
                    &mut plain_assign,
                    &mut raw,
                    pipe_id,
                );
                note_sep(&mut pending_sep, SegSep::Other);
            }
            '&' if word_raw && is_redir_amp_prefix(&word) => {
                word.push(c);
                has_word = true;
            }
            '&' | '|' => {
                let doubled = chars.peek() == Some(&c);
                if doubled {
                    chars.next();
                } else if c == '&' {
                    backgrounded = true;
                }
                let sep = match (c, doubled) {
                    ('&', true) => SegSep::And,
                    ('|', false) => SegSep::Pipe,
                    _ => SegSep::Other,
                };
                flush_word(
                    &mut seg,
                    &mut word,
                    &mut has_word,
                    &mut word_subst,
                    &mut seg_subst,
                    &mut word_plain,
                    &mut seg_plain,
                    &mut word_raw,
                    &mut seg_raw,
                );
                flush_seg(
                    &mut segs,
                    &mut subst,
                    &mut seps,
                    &mut pending_sep,
                    &mut pipe_ids,
                    &mut seg,
                    &mut seg_subst,
                    &mut seg_plain,
                    &mut seg_raw,
                    &mut plain_assign,
                    &mut raw,
                    pipe_id,
                );
                note_sep(&mut pending_sep, sep);
                if c == '&' || doubled {
                    pipe_id += 1;
                }
            }
            _ if c.is_whitespace() => {
                flush_word(
                    &mut seg,
                    &mut word,
                    &mut has_word,
                    &mut word_subst,
                    &mut seg_subst,
                    &mut word_plain,
                    &mut seg_plain,
                    &mut word_raw,
                    &mut seg_raw,
                );
            }
            _ => {
                word.push(c);
                has_word = true;
            }
        }
    }
    if escape || in_single || in_double || !pending_heredocs.is_empty() {
        return Err("unparseable shell syntax");
    }
    flush_word(
        &mut seg,
        &mut word,
        &mut has_word,
        &mut word_subst,
        &mut seg_subst,
        &mut word_plain,
        &mut seg_plain,
        &mut word_raw,
        &mut seg_raw,
    );
    flush_seg(
        &mut segs,
        &mut subst,
        &mut seps,
        &mut pending_sep,
        &mut pipe_ids,
        &mut seg,
        &mut seg_subst,
        &mut seg_plain,
        &mut seg_raw,
        &mut plain_assign,
        &mut raw,
        pipe_id,
    );
    Ok(ParsedLine {
        segments: segs,
        subst,
        plain_assign,
        raw,
        seps,
        has_group,
        backgrounded,
        pipe_ids,
        nested,
        nested_seg_idx,
        heredocs,
    })
}

fn read_heredoc_spec(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<(bool, String, bool), &'static str> {
    let strip_tabs = chars.peek() == Some(&'-');
    if strip_tabs {
        chars.next();
    }
    while chars.peek().is_some_and(|&n| n == ' ' || n == '\t') {
        chars.next();
    }
    let mut delim = String::new();
    let mut quoted = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    while let Some(&nc) = chars.peek() {
        if escape {
            chars.next();
            delim.push(nc);
            escape = false;
            continue;
        }
        if in_single {
            chars.next();
            if nc == '\'' {
                in_single = false;
            } else {
                delim.push(nc);
            }
            continue;
        }
        if in_double {
            chars.next();
            match nc {
                '"' => in_double = false,
                '\\' => escape = true,
                _ => delim.push(nc),
            }
            continue;
        }
        if nc.is_whitespace() || matches!(nc, ';' | '&' | '|' | '(' | ')' | '<' | '>') {
            break;
        }
        chars.next();
        match nc {
            '\'' => {
                in_single = true;
                quoted = true;
            }
            '"' => {
                in_double = true;
                quoted = true;
            }
            '\\' => {
                escape = true;
                quoted = true;
            }
            _ => delim.push(nc),
        }
    }
    if escape || in_single || in_double || delim.is_empty() {
        return Err("unparseable shell syntax");
    }
    Ok((strip_tabs, delim, quoted))
}

fn is_heredoc_delim(line: &str, delim: &str, strip_tabs: bool) -> bool {
    let trimmed = if strip_tabs {
        line.trim_start_matches('\t')
    } else {
        line
    };
    trimmed == delim
}

fn consume_heredocs(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    pending: &mut Vec<PendingHeredoc>,
    heredocs: &mut Vec<Heredoc>,
    nested: &mut Vec<String>,
    nested_seg_idx: &mut Vec<usize>,
) -> Result<(), &'static str> {
    for p in pending.drain(..) {
        let mut body = String::new();
        let mut line = String::new();
        let mut closed = false;
        for c in chars.by_ref() {
            if c == '\n' {
                if is_heredoc_delim(&line, &p.delim, p.strip_tabs) {
                    closed = true;
                    line.clear();
                    break;
                }
                body.push_str(&line);
                body.push('\n');
                line.clear();
            } else {
                line.push(c);
            }
        }
        if !closed && is_heredoc_delim(&line, &p.delim, p.strip_tabs) {
            closed = true;
        }
        if !closed {
            return Err("unparseable shell syntax");
        }
        if !p.quoted {
            extract_unquoted_substitutions(&body, p.seg_idx, nested, nested_seg_idx)?;
        }
        heredocs.push(Heredoc {
            seg_idx: p.seg_idx,
            pipe_id: p.pipe_id,
            body,
            quoted: p.quoted,
        });
    }
    Ok(())
}

fn extract_unquoted_substitutions(
    body: &str,
    seg_idx: usize,
    nested: &mut Vec<String>,
    nested_seg_idx: &mut Vec<usize>,
) -> Result<(), &'static str> {
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == '$' && chars.peek() == Some(&'(') {
            chars.next();
            nested.push(read_cmd_subst(&mut chars)?);
            nested_seg_idx.push(seg_idx);
        } else if c == '`' {
            nested.push(read_backtick(&mut chars)?);
            nested_seg_idx.push(seg_idx);
        }
    }
    Ok(())
}

fn read_cmd_subst(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<String, &'static str> {
    let mut depth = 1usize;
    let mut out = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    while let Some(c) = chars.next() {
        if escape {
            escape = false;
            out.push(c);
            continue;
        }
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            out.push(c);
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => escape = true,
                _ => {}
            }
            out.push(c);
            continue;
        }
        if c == '$' && chars.peek() == Some(&'\'') {
            return Err("unparseable shell syntax");
        }
        match c {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => escape = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(out);
                }
            }
            _ => {}
        }
        out.push(c);
    }
    Err("unparseable shell syntax")
}

fn read_backtick(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<String, &'static str> {
    let mut out = String::new();
    let mut escape = false;
    for c in chars.by_ref() {
        if escape {
            escape = false;
            out.push(c);
            continue;
        }
        match c {
            '\\' => {
                escape = true;
                out.push(c);
            }
            '`' => return Ok(out),
            _ => out.push(c),
        }
    }
    Err("unparseable shell syntax")
}
