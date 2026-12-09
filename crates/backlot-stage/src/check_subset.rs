//! Validated, POSIX-quoted subset arguments for `backlot check-run <name> -- <subset...>`.

use crate::cli::Fail;
use std::path::{Path, PathBuf};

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
        return Err(Fail::refused(format!(
            "too many subset arguments ({} > {MAX_SUBSET_ARGS})",
            subset.len()
        )));
    }
    let canonical_root = work_area
        .canonicalize()
        .map_err(|e| Fail::refused(format!("cannot canonicalize work area: {e}")))?;
    validate_subset(subset, work_area, &canonical_root)?;
    let quoted = subset
        .iter()
        .map(|a| posix_quote(a))
        .collect::<Vec<_>>()
        .join(" ");

    if let Some(pos) = find_unquoted_dash_dash(check_run)? {
        let (before, after) = (check_run[..pos].trim_end(), &check_run[pos..]);
        let has_lint = after[2..]
            .split_whitespace()
            .any(|tok| LINT_FLAG_PREFIXES.iter().any(|p| tok.starts_with(p)));
        if has_lint {
            return Err(Fail::refused(
                "check `--` forwards lint flags (-D/-W/-A/-F)",
            ));
        }
        return Ok(format!("{before} {quoted} {after}"));
    }
    Ok(format!("{} {quoted}", check_run.trim_end()))
}

fn validate_subset(subset: &[String], work_area: &Path, root: &Path) -> Result<(), Fail> {
    let mut expect_rootdir = false;
    for arg in subset {
        if arg.chars().any(char::is_control) {
            return Err(Fail::refused("subset argument contains control characters"));
        }
        if is_forbidden_flag(arg) {
            return Err(Fail::refused(format!("subset flag `{arg}` is forbidden")));
        }
        if expect_rootdir {
            check_contained(arg, work_area, root)?;
            expect_rootdir = false;
            continue;
        }
        if arg == "--rootdir" {
            expect_rootdir = true;
            continue;
        }
        let target = if arg.starts_with('-') {
            arg.split_once('=')
                .map(|(_, v)| v)
                .filter(|v| is_path_like(v, work_area))
        } else {
            is_path_like(arg, work_area).then_some(arg.as_str())
        };
        if let Some(path_tok) = target {
            check_contained(path_tok, work_area, root)?;
        }
    }
    if expect_rootdir {
        return Err(Fail::refused("--rootdir requires a value inside work area"));
    }
    Ok(())
}

fn is_forbidden_flag(arg: &str) -> bool {
    let long_or_eq = FORBIDDEN_VALUE_FLAGS
        .iter()
        .any(|f| arg == *f || arg.strip_prefix(f).is_some_and(|r| r.starts_with('=')));
    let short =
        !arg.starts_with("--") && FORBIDDEN_SHORT_PREFIXES.iter().any(|p| arg.starts_with(p));
    long_or_eq || short
}

fn is_path_like(tok: &str, work_area: &Path) -> bool {
    tok.starts_with(['/', '~', '.'])
        || tok == ".."
        || tok.contains(['/', '\\'])
        || work_area.join(tok).symlink_metadata().is_ok()
}

fn check_contained(raw: &str, work_area: &Path, canonical_root: &Path) -> Result<(), Fail> {
    if raw.starts_with('~') {
        return Err(Fail::refused(format!("subset path `{raw}` uses `~`")));
    }
    let cand = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        work_area.join(raw)
    };
    let resolved = crate::readonly_path::resolve_path(&cand)
        .map_err(|reason| Fail::refused(format!("subset path `{raw}` rejected: {reason}")))?;
    if !resolved.starts_with(canonical_root) {
        return Err(Fail::refused(format!(
            "subset path `{raw}` escapes work area"
        )));
    }
    Ok(())
}

fn posix_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

fn find_unquoted_dash_dash(run: &str) -> Result<Option<usize>, Fail> {
    let mut chars = run.char_indices().peekable();
    let mut tok_start: Option<usize> = None;
    let mut tok_plain = true;
    let mut dash_pos: Option<usize> = None;

    while let Some((idx, ch)) = chars.next() {
        if matches!(ch, '\n' | '\r') {
            return Err(Fail::refused("check command contains unquoted newline"));
        }
        if ch.is_whitespace() {
            if tok_plain
                && let Some(s) = tok_start
                && &run[s..idx] == "--"
            {
                dash_pos.get_or_insert(s);
            }
            tok_start = None;
            tok_plain = true;
            continue;
        }
        tok_start.get_or_insert(idx);
        match ch {
            ';' | '|' | '&' | '>' | '<' | '`' => {
                return Err(Fail::refused(format!("check command has unquoted `{ch}`")));
            }
            '$' if chars.peek().is_some_and(|(_, next)| *next == '(') => {
                return Err(Fail::refused("check command has unquoted `$(`"));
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
    if tok_plain
        && let Some(s) = tok_start
        && &run[s..] == "--"
    {
        dash_pos.get_or_insert(s);
    }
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
