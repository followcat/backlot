//! Byte-span tokenizer and replacement engine for [`crate::redact`].

use std::cmp::Reverse;

#[derive(Debug, Clone)]
pub(super) struct WordToken {
    pub start: usize,
    pub end: usize,
    pub unquoted: String,
}

#[derive(Debug, Clone)]
pub(super) enum Item {
    Op,
    Word(WordToken),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Mask {
    pub start: usize,
    pub end: usize,
    pub repl: &'static str,
}

pub(super) fn tokenize_shell(s: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < s.len() {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t') {
            i += 1;
            continue;
        }
        if matches!(b, b'\r' | b'\n' | b'\0' | b';' | b'(' | b')') {
            items.push(Item::Op);
            i += 1;
            continue;
        }
        if b == b'|' || b == b'&' {
            i += if bytes.get(i + 1) == Some(&b) { 2 } else { 1 };
            items.push(Item::Op);
            continue;
        }
        let start = i;
        let mut unquoted = String::new();
        let (mut in_single, mut in_double, mut escape) = (false, false, false);
        while i < s.len() {
            let c = s[i..].chars().next().unwrap();
            let next = i + c.len_utf8();
            if escape {
                escape = false;
                unquoted.push(c);
            } else if in_single {
                if c == '\'' {
                    in_single = false;
                } else {
                    unquoted.push(c);
                }
            } else if in_double {
                match c {
                    '"' => in_double = false,
                    '\\' => escape = true,
                    _ => unquoted.push(c),
                }
            } else {
                match c {
                    '\'' => in_single = true,
                    '"' => in_double = true,
                    '\\' => escape = true,
                    ' ' | '\t' | '\r' | '\n' | '\0' | '|' | '&' | ';' | '(' | ')' => break,
                    _ => unquoted.push(c),
                }
            }
            i = next;
        }
        items.push(Item::Word(WordToken {
            start,
            end: i,
            unquoted,
        }));
    }
    items
}

pub(super) fn is_outer_quoted(raw: &str) -> bool {
    (raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"'))
        || (raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\''))
}

pub(super) fn mask_after_eq(s: &str, base: usize, w: &WordToken, masks: &mut Vec<Mask>) {
    let raw = &s[w.start..w.end];
    let Some(eq_rel) = raw.find('=') else {
        return;
    };
    let val_end = if is_outer_quoted(raw) {
        w.end - 1
    } else {
        w.end
    };
    let start = base + w.start + eq_rel + 1;
    let end = (base + val_end).max(start);
    masks.push(Mask {
        start,
        end,
        repl: "***",
    });
}

pub(super) fn mask_after_short_opt_char(
    s: &str,
    base: usize,
    w: &WordToken,
    unquoted_prefix_len: usize,
    masks: &mut Vec<Mask>,
) {
    let raw = &s[w.start..w.end];
    let mut logical = 0usize;
    let (mut in_s, mut in_d, mut esc) = (false, false, false);
    let mut cut_rel = None;
    for (idx, c) in raw.char_indices() {
        if logical == unquoted_prefix_len {
            cut_rel = Some(idx);
            break;
        }
        if esc {
            esc = false;
            logical += 1;
        } else if in_s {
            if c == '\'' {
                in_s = false;
            } else {
                logical += 1;
            }
        } else if in_d {
            if c == '"' {
                in_d = false;
            } else if c == '\\' {
                esc = true;
            } else {
                logical += 1;
            }
        } else {
            match c {
                '\'' => in_s = true,
                '"' => in_d = true,
                '\\' => esc = true,
                _ => logical += 1,
            }
        }
    }
    let Some(rel) = cut_rel else {
        return;
    };
    let val_end = if is_outer_quoted(raw) {
        w.end - 1
    } else {
        w.end
    };
    let start = base + w.start + rel;
    let end = (base + val_end).max(start);
    masks.push(Mask {
        start,
        end,
        repl: "***",
    });
}

pub(super) fn collect_url_masks(s: &str, base: usize, masks: &mut Vec<Mask>) {
    let mut search = 0usize;
    while let Some(rel) = s[search..].find("://") {
        let sep = search + rel;
        search = sep + 3;
        if !has_valid_scheme(&s[..sep]) {
            continue;
        }
        let auth_start = sep + 3;
        let auth_end = s[auth_start..]
            .find(|c: char| {
                c.is_whitespace()
                    || c == '\0'
                    || matches!(
                        c,
                        '\'' | '"' | ';' | '|' | '&' | '(' | ')' | '/' | '?' | '#'
                    )
            })
            .map(|r| auth_start + r)
            .unwrap_or(s.len());
        let auth = &s[auth_start..auth_end];
        if let Some(at_rel) = auth.rfind('@') {
            let userinfo = &auth[..at_rel];
            let hostpart = &auth[at_rel + 1..];
            if userinfo.contains(':') && !hostpart.is_empty() {
                masks.push(Mask {
                    start: base + auth_start,
                    end: base + auth_start + at_rel,
                    repl: "***",
                });
            }
        }
    }
}

pub(super) fn redact_urls_in_text(s: &str) -> String {
    let mut masks = Vec::new();
    collect_url_masks(s, 0, &mut masks);
    apply_masks(s, masks)
}

fn has_valid_scheme(prefix: &str) -> bool {
    let b = prefix.as_bytes();
    let mut start = b.len();
    while start > 0
        && (b[start - 1].is_ascii_alphanumeric() || matches!(b[start - 1], b'+' | b'.' | b'-'))
    {
        start -= 1;
    }
    start < b.len() && b[start].is_ascii_alphabetic()
}

pub(super) fn apply_masks(s: &str, mut masks: Vec<Mask>) -> String {
    if masks.is_empty() {
        return s.to_string();
    }
    masks.sort_by_key(|m| (m.start, Reverse(m.end)));
    let mut out = String::with_capacity(s.len());
    let mut pos = 0usize;
    for m in masks {
        if m.start < pos {
            continue;
        }
        out.push_str(&s[pos..m.start]);
        out.push_str(m.repl);
        pos = m.end;
    }
    out.push_str(&s[pos..]);
    out
}
