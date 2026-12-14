//! Raw shell separators for the read-only `cd ...;` proof. The guard lexer
//! folds `;`, newlines, `||` and grouping into `SegSep::Other`, so the raw
//! line is scanned here to tell a literal `;` apart from the strict
//! refusals without editing the shared lexer.

use std::path::PathBuf;

use crate::guard_shell_lex::SegSep;

/// The separator really joining two lexed segments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sep {
    And,
    Pipe,
    Semicolon,
    Other,
}

pub(crate) fn boundary(seps: &[SegSep], raw: Option<&[String]>, idx: usize) -> Option<Sep> {
    let sep = *seps.get(idx)?;
    Some(match sep {
        SegSep::And => Sep::And,
        SegSep::Pipe => Sep::Pipe,
        SegSep::Other => match raw.and_then(|r| r.get(idx)).map(String::as_str) {
            Some(";") => Sep::Semicolon,
            _ => Sep::Other,
        },
    })
}

fn is_redir_amp_prefix(word: &str) -> bool {
    let Some(prefix) = word.strip_suffix('>').or_else(|| word.strip_suffix('<')) else {
        return false;
    };
    prefix.bytes().all(|b| b.is_ascii_digit())
}

fn flush_word(
    word: &mut String,
    has_word: &mut bool,
    word_raw: &mut bool,
    seg_has_words: &mut bool,
) {
    if *has_word {
        word.clear();
        *has_word = false;
        *word_raw = true;
        *seg_has_words = true;
    }
}

fn flush_segment(
    out: &mut Vec<String>,
    pending: &mut Option<String>,
    seg_has_words: &mut bool,
    segments: &mut usize,
) {
    if *seg_has_words {
        if *segments > 0 {
            out.push(pending.take().unwrap_or_else(|| "other".to_owned()));
        }
        *pending = None;
        *seg_has_words = false;
        *segments += 1;
    }
}

fn note_sep(pending: &mut Option<String>, token: &str) {
    *pending = Some(match pending.take() {
        None => token.to_owned(),
        Some(_) => "combination".to_owned(),
    });
}

fn separator(c: char, doubled: bool) -> &'static str {
    match (c, doubled) {
        ('&', true) => "&&",
        ('|', true) => "||",
        ('|', false) => "|",
        _ => "&",
    }
}

/// Raw separators between segments, in the same order as the guard lexer's
/// `seps`. Only `;` versus `||`/newline needs telling apart, so this mirrors
/// quotes, escapes, comments and the `>&` word rule; substitutions, heredocs
/// and grouping are refused before it runs.
pub(crate) fn raw_separators(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut pending: Option<String> = None;
    let mut word = String::new();
    let mut has_word = false;
    let mut word_raw = true;
    let mut seg_has_words = false;
    let mut segments = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if escape {
            escape = false;
            if c != '\n' {
                word.push(c);
                has_word = true;
                word_raw = false;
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
        if (c == '$' && chars.peek() == Some(&'(')) || c == '`' {
            return None;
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
        if (c == '$' && chars.peek() == Some(&'\''))
            || (matches!(c, '<' | '>') && chars.peek() == Some(&'('))
        {
            return None;
        }
        if c == '<' && chars.peek() == Some(&'<') {
            return None;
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
            }
            '"' => {
                in_double = true;
                has_word = true;
                word_raw = false;
            }
            '\\' => escape = true,
            '\n' => {
                flush_word(&mut word, &mut has_word, &mut word_raw, &mut seg_has_words);
                flush_segment(&mut out, &mut pending, &mut seg_has_words, &mut segments);
                note_sep(&mut pending, "newline");
            }
            ';' => {
                flush_word(&mut word, &mut has_word, &mut word_raw, &mut seg_has_words);
                flush_segment(&mut out, &mut pending, &mut seg_has_words, &mut segments);
                note_sep(&mut pending, ";");
            }
            '(' | ')' => return None,
            '&' if word_raw && is_redir_amp_prefix(&word) => {
                word.push(c);
                has_word = true;
            }
            '&' | '|' => {
                let doubled = chars.peek() == Some(&c);
                if doubled {
                    chars.next();
                }
                flush_word(&mut word, &mut has_word, &mut word_raw, &mut seg_has_words);
                flush_segment(&mut out, &mut pending, &mut seg_has_words, &mut segments);
                note_sep(&mut pending, separator(c, doubled));
            }
            _ if c.is_whitespace() => {
                flush_word(&mut word, &mut has_word, &mut word_raw, &mut seg_has_words)
            }
            _ => {
                word.push(c);
                has_word = true;
            }
        }
    }
    if escape || in_single || in_double {
        return None;
    }
    flush_word(&mut word, &mut has_word, &mut word_raw, &mut seg_has_words);
    flush_segment(&mut out, &mut pending, &mut seg_has_words, &mut segments);
    Some(out)
}

pub(crate) fn push_unique(set: &mut Vec<PathBuf>, path: PathBuf) {
    if !set.contains(&path) {
        set.push(path);
    }
}
