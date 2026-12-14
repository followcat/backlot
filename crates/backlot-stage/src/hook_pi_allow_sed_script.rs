//! sed script command scanner for the writable-actor auto-allow classifier.
//!
//! `script_writes_or_execs` is conservative about write/exec commands.
//! `script_reads_outside` walks the script at command positions so `r`/`R`
//! read targets are proven against the read roots instead of being mistaken
//! for text inside a regex or a substitution replacement.

use std::path::Path;

use super::AllowCtx;
use super::paths::inside_roots;

/// Any unescaped `w`/`W` asks: it is a named-file write, possibly inside a
/// regex or an `s///` replacement, where a false ask beats a missed write.
pub(super) fn script_writes_or_execs(script: &str) -> bool {
    let chars: Vec<char> = script.chars().collect();
    let mut escaped = false;
    for (idx, c) in chars.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if *c == '\\' {
            escaped = true;
            continue;
        }
        if matches!(*c, 'w' | 'W') {
            return true;
        }
        if *c == '/' {
            // Substitution exec flag: `s/a/b/e`, `s/a/b/Ie`, `s/a/b/00000001e`, `s/a/b/ge `.
            let run: String = chars
                .iter()
                .skip(idx + 1)
                .take_while(|f| "giImMnp0123456789e \t".contains(**f))
                .copied()
                .collect();
            let after = chars.get(idx + 1 + run.len()).copied();
            if run.contains('e') && after.is_none_or(|n| matches!(n, ';' | '\n' | '}' | '#')) {
                return true;
            }
        }
        if *c == 'e' {
            // Standalone `e` command, possibly behind an address (`1e cmd`).
            let boundary = idx == 0
                || chars[idx - 1].is_whitespace()
                || matches!(chars[idx - 1], ';' | '{' | '}' | ',' | '$' | '/')
                || chars[idx - 1].is_ascii_digit();
            let after = chars.get(idx + 1).copied();
            if boundary && after.is_none_or(|n| n.is_whitespace() || matches!(n, ';' | '}' | '\n'))
            {
                return true;
            }
        }
    }
    false
}

/// True when a `r`/`R` read command names a target that is not proven inside
/// the read roots. A target may be empty or the script unparseable: both ask.
pub(super) fn script_reads_outside(script: &str, cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let Some(targets) = read_targets(script) else {
        // An unproven script shape asks rather than falling through to allow.
        return true;
    };
    targets
        .iter()
        .any(|target| target.is_empty() || !inside_roots(target, cwd, &ctx.read_roots, ctx))
}

/// Collect `r`/`R` file names at command positions. `None` means the script
/// uses a shape this scanner cannot prove.
///
/// sed's `r`/`R`/`a`/`i`/`c`/`w`/`W` arguments run to the end of the line, and
/// `s`/`y` fields hide text behind their own delimiter, so a plain character
/// scan would confuse both ways: it misses alternate-delimiter addresses and
/// it flags `r` inside a replacement. Label, branch and version arguments are
/// ended by whitespace, so `: x r file`, `b x r file`, `t x r file` and
/// `v 4.0 r file` all reach a following read command.
fn read_targets(script: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = script.chars().collect();
    let mut i = 0usize;
    let mut targets = Vec::new();
    loop {
        skip_blanks(&chars, &mut i);
        let Some(&c) = chars.get(i) else {
            return Some(targets);
        };
        match c {
            '#' => skip_line(&chars, &mut i),
            ';' | '\n' | '}' => i += 1,
            _ => {
                parse_addresses(&chars, &mut i)?;
                skip_blanks(&chars, &mut i);
                let &cmd = chars.get(i)?;
                i += 1;
                match cmd {
                    'r' | 'R' => {
                        skip_blanks(&chars, &mut i);
                        let start = i;
                        skip_line(&chars, &mut i);
                        targets.push(chars[start..i].iter().collect());
                    }
                    'a' | 'i' | 'c' => skip_line(&chars, &mut i),
                    's' => {
                        let delim = delimiter(&chars, &mut i)?;
                        parse_field(&chars, &mut i, delim, true)?;
                        parse_field(&chars, &mut i, delim, false)?;
                        parse_s_flags(&chars, &mut i)?;
                    }
                    'y' => {
                        let delim = delimiter(&chars, &mut i)?;
                        parse_field(&chars, &mut i, delim, false)?;
                        parse_field(&chars, &mut i, delim, false)?;
                    }
                    'b' | 't' | 'T' | ':' | 'v' => skip_argument(&chars, &mut i),
                    'q' | 'Q' | 'l' => skip_optional_number(&chars, &mut i),
                    '=' | 'd' | 'D' | 'g' | 'G' | 'h' | 'H' | 'n' | 'N' | 'p' | 'P' | 'x' | 'z'
                    | '{' => {}
                    // `w`/`W` writes and `e` execs are refused before this scan;
                    // any other command is outside the proven set.
                    _ => return None,
                }
            }
        }
    }
}

fn skip_blanks(chars: &[char], i: &mut usize) {
    while chars.get(*i).is_some_and(|c| matches!(*c, ' ' | '\t')) {
        *i += 1;
    }
}

fn skip_line(chars: &[char], i: &mut usize) {
    while chars.get(*i).is_some_and(|c| *c != '\n') {
        *i += 1;
    }
}

/// A label, branch or version argument ends at whitespace, `;` or a newline.
/// GNU sed does not extend it to the end of the line, so consuming separators
/// only would hide the `r`/`R` command that follows in the same line.
fn skip_argument(chars: &[char], i: &mut usize) {
    skip_blanks(chars, i);
    while chars
        .get(*i)
        .is_some_and(|c| !c.is_whitespace() && *c != ';')
    {
        *i += 1;
    }
}

fn skip_optional_number(chars: &[char], i: &mut usize) {
    while chars.get(*i).is_some_and(|c| c.is_ascii_digit()) {
        *i += 1;
    }
}

/// Strict allowlist for `s` substitution flags regardless of delimiter, flag
/// count, or surrounding blanks. Rejects `e`, `w`, `W`, and any unknown flag.
fn parse_s_flags(chars: &[char], i: &mut usize) -> Option<()> {
    while let Some(&c) = chars.get(*i) {
        match c {
            ';' | '\n' | '}' | '#' => return Some(()),
            ' ' | '\t' => *i += 1,
            'g' | 'i' | 'I' | 'm' | 'M' | 'p' | '0'..='9' => *i += 1,
            _ => return None,
        }
    }
    Some(())
}

/// `[address[,address]][!]` before a command. `None` when the shape cannot be
/// parsed; an absent address is fine.
fn parse_addresses(chars: &[char], i: &mut usize) -> Option<()> {
    match chars.get(*i) {
        Some(c) if is_address_start(c) => {
            parse_address(chars, i)?;
            if chars.get(*i) == Some(&',') {
                *i += 1;
                skip_blanks(chars, i);
                parse_address(chars, i)?;
            }
        }
        _ => {}
    }
    if chars.get(*i) == Some(&'!') {
        *i += 1;
    }
    Some(())
}

fn is_address_start(c: &char) -> bool {
    c.is_ascii_digit() || matches!(*c, '$' | '/' | '\\' | '~' | '+')
}

fn parse_address(chars: &[char], i: &mut usize) -> Option<()> {
    match *chars.get(*i)? {
        '0'..='9' => {
            skip_optional_number(chars, i);
            if chars.get(*i) == Some(&'~') {
                *i += 1;
                require_number(chars, i)?;
            }
        }
        '$' => *i += 1,
        '~' | '+' => {
            *i += 1;
            require_number(chars, i)?;
        }
        '/' => {
            *i += 1;
            parse_field(chars, i, '/', true)?;
        }
        '\\' => {
            *i += 1;
            let delim = *chars.get(*i)?;
            if delim == '\n' {
                return None;
            }
            *i += 1;
            parse_field(chars, i, delim, true)?;
        }
        _ => return None,
    }
    Some(())
}

fn require_number(chars: &[char], i: &mut usize) -> Option<()> {
    let start = *i;
    skip_optional_number(chars, i);
    (*i > start).then_some(())
}

fn delimiter(chars: &[char], i: &mut usize) -> Option<char> {
    let &delim = chars.get(*i)?;
    if matches!(delim, '\n' | '\\') {
        return None;
    }
    *i += 1;
    Some(delim)
}

/// Consume one POSIX regex bracket expression `[...]` starting at `[`.
/// Handles leading `^`, leading `]` / `^]`, and `[:class:]` / `[.coll.]` /
/// `[=equiv=]` sub-expressions. Backslash inside `[...]` fails closed because
/// GNU and POSIX sed disagree on its escaping semantics.
fn parse_bracket_expr(chars: &[char], i: &mut usize) -> Option<()> {
    *i += 1; // consume opening '['
    if chars.get(*i) == Some(&'^') {
        *i += 1;
    }
    if chars.get(*i) == Some(&']') {
        *i += 1;
    }
    loop {
        let &c = chars.get(*i)?;
        if matches!(c, '\n' | '\\') {
            return None;
        }
        if c == '['
            && let Some(&tag) = chars.get(*i + 1)
            && matches!(tag, ':' | '.' | '=')
        {
            *i += 2;
            loop {
                let &inner = chars.get(*i)?;
                if matches!(inner, '\n' | '\\') {
                    return None;
                }
                if inner == tag && chars.get(*i + 1) == Some(&']') {
                    *i += 2;
                    break;
                }
                *i += 1;
            }
            continue;
        }
        if c == ']' {
            *i += 1;
            return Some(());
        }
        *i += 1;
    }
}

/// Consume one `s`/`y`/address field through its closing (unescaped) delimiter.
fn parse_field(chars: &[char], i: &mut usize, delim: char, is_regex: bool) -> Option<()> {
    let mut escaped = false;
    loop {
        let &c = chars.get(*i)?;
        if escaped {
            escaped = false;
            *i += 1;
            continue;
        }
        if c == '\\' {
            escaped = true;
            *i += 1;
            continue;
        }
        if c == delim {
            *i += 1;
            return Some(());
        }
        if is_regex && c == '[' {
            parse_bracket_expr(chars, i)?;
            continue;
        }
        if c == '\n' {
            // A raw newline inside a field is not a shape this scanner proves.
            return None;
        }
        *i += 1;
    }
}
