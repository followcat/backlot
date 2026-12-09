//! Validated, POSIX-quoted subset arguments for `backlot check-run <name> -- <subset...>`.

use crate::cli::Fail;
use std::path::Path;

const MAX_SUBSET_ARGS: usize = 64;

const FORBIDDEN_VALUE_FLAGS: &[&str] = &[
    "--command",
    "--exec",
    "-exec",
    "--confcutdir",
    "--override-ini",
    "--manifest-path",
    "--target-dir",
    "--config",
    "--eval",
];

const FORBIDDEN_SHORT_PREFIXES: &[&str] = &["-c", "-o", "-Z", "-e"];
const LINT_FLAG_PREFIXES: &[&str] = &["-D", "-W", "-A", "-F"];
const LONG_LINT_FLAGS: &[&str] = &["--deny", "--warn", "--allow", "--forbid"];

/// Build an effective shell command for `check_run` narrowed by `subset` inside `work_area`.
pub(crate) fn build_command(
    check_run: &str,
    subset: &[String],
    work_area: &Path,
) -> Result<String, Fail> {
    if subset.is_empty() {
        return Err(Fail::usage("subset arguments after `--` must not be empty"));
    }
    if subset.len() > MAX_SUBSET_ARGS {
        return Err(Fail::refused("too many subset arguments (max 64)"));
    }
    let canonical_root = work_area
        .canonicalize()
        .map_err(|e| Fail::refused(format!("cannot canonicalize work area: {e}")))?;
    validate_subset(subset, &canonical_root)?;
    let quoted = subset
        .iter()
        .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ");

    if let Some(pos) = find_unquoted_dash_dash(check_run)? {
        let (before, after) = (check_run[..pos].trim_end(), &check_run[pos..]);
        let has_lint = after[2..].split_whitespace().any(|t| {
            LINT_FLAG_PREFIXES.iter().any(|p| t.starts_with(p)) || has_flag(LONG_LINT_FLAGS, t)
        });
        if has_lint {
            return Err(Fail::refused("check `--` forwards rustc lint flags"));
        }
        return Ok(format!("{before} {quoted} {after}"));
    }
    Ok(format!("{} {quoted}", check_run.trim_end()))
}

fn validate_subset(subset: &[String], root: &Path) -> Result<(), Fail> {
    let mut expect_rootdir = false;
    for arg in subset {
        if arg.chars().any(char::is_control) {
            return Err(Fail::refused("subset argument contains control characters"));
        }
        if is_forbidden_flag(arg) {
            return Err(Fail::refused(format!("subset flag `{arg}` is forbidden")));
        }
        if expect_rootdir {
            check_contained(arg, root)?;
            expect_rootdir = false;
        } else if arg == "--rootdir" {
            expect_rootdir = true;
        } else if arg.starts_with('-') {
            check_flag_token(arg, root)?;
        } else {
            check_if_path(arg, root)?;
        }
    }
    if expect_rootdir {
        return Err(Fail::refused("--rootdir requires a value inside work area"));
    }
    Ok(())
}

fn has_flag(flags: &[&str], tok: &str) -> bool {
    flags
        .iter()
        .any(|f| tok == *f || tok.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
}

fn is_forbidden_flag(arg: &str) -> bool {
    has_flag(FORBIDDEN_VALUE_FLAGS, arg)
        || (!arg.starts_with("--") && FORBIDDEN_SHORT_PREFIXES.iter().any(|p| arg.starts_with(p)))
}

fn check_flag_token(arg: &str, root: &Path) -> Result<(), Fail> {
    let (head, tail) = arg
        .split_once('=')
        .map_or((arg, None), |(f, v)| (f, Some(v)));
    if head.contains(['/', '\\', '~']) {
        return Err(Fail::refused(format!(
            "subset flag `{head}` has path chars"
        )));
    }
    if root.join(head).symlink_metadata().is_ok() {
        check_contained(head, root)?;
    }
    if !head.starts_with("--") {
        for (i, _) in head[1..].char_indices() {
            check_if_path(&head[1 + i..], root)?;
        }
    }
    if let Some(val) = tail {
        check_if_path(val, root)?;
        if val.starts_with('-') {
            return check_flag_token(val, root);
        }
    }
    Ok(())
}

fn check_if_path(tok: &str, root: &Path) -> Result<(), Fail> {
    let path_like = tok.starts_with(['/', '~', '.'])
        || tok.contains(['/', '\\'])
        || root.join(tok).symlink_metadata().is_ok();
    if path_like {
        check_contained(tok, root)?;
    }
    Ok(())
}

fn check_contained(raw: &str, canonical_root: &Path) -> Result<(), Fail> {
    if raw.starts_with('~') {
        return Err(Fail::refused(format!("subset path `{raw}` uses `~`")));
    }
    let resolved = crate::readonly_path::resolve_path(&canonical_root.join(raw))
        .map_err(|reason| Fail::refused(format!("subset path `{raw}` rejected: {reason}")))?;
    if !resolved.starts_with(canonical_root) {
        return Err(Fail::refused(format!(
            "subset path `{raw}` escapes work area"
        )));
    }
    Ok(())
}

fn compound_err(what: &str) -> Fail {
    Fail::refused(format!(
        "compound checks do not accept subset arguments ({what})"
    ))
}

fn mark_dash(plain: bool, start: Option<usize>, run: &str, end: usize, pos: &mut Option<usize>) {
    if plain
        && let Some(s) = start
        && &run[s..end] == "--"
    {
        pos.get_or_insert(s);
    }
}

fn find_unquoted_dash_dash(run: &str) -> Result<Option<usize>, Fail> {
    let mut chars = run.char_indices().peekable();
    let mut tok_start: Option<usize> = None;
    let mut tok_plain = true;
    let mut dash_pos: Option<usize> = None;

    while let Some((idx, ch)) = chars.next() {
        if matches!(ch, '\n' | '\r') {
            return Err(compound_err("unquoted newline"));
        }
        if ch.is_whitespace() {
            mark_dash(tok_plain, tok_start, run, idx, &mut dash_pos);
            tok_start = None;
            tok_plain = true;
            continue;
        }
        tok_start.get_or_insert(idx);
        match ch {
            ';' | '|' | '&' | '>' | '<' | '`' => {
                return Err(compound_err(&format!("unquoted `{ch}`")));
            }
            '$' if chars.peek().is_some_and(|(_, next)| *next == '(') => {
                return Err(compound_err("unquoted `$(`"));
            }
            '\\' => {
                tok_plain = false;
                if chars.next().is_none() {
                    return Err(Fail::refused("check command ends with dangling backslash"));
                }
            }
            '\'' => {
                tok_plain = false;
                if !chars.by_ref().any(|(_, q)| q == '\'') {
                    return Err(Fail::refused("check command has unclosed single quote"));
                }
            }
            '"' => {
                tok_plain = false;
                if !consume_double_quoted(&mut chars)? {
                    return Err(Fail::refused("check command has unclosed double quote"));
                }
            }
            _ => {}
        }
    }
    mark_dash(tok_plain, tok_start, run, run.len(), &mut dash_pos);
    Ok(dash_pos)
}

fn consume_double_quoted<I: Iterator<Item = (usize, char)>>(chars: &mut I) -> Result<bool, Fail> {
    while let Some((_, qch)) = chars.next() {
        if qch == '\\' && chars.next().is_none() {
            return Err(Fail::refused("check command ends with dangling backslash"));
        } else if qch == '"' {
            return Ok(true);
        }
    }
    Ok(false)
}
