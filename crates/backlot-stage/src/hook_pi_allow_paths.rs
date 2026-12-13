//! Path proof helpers for the writable-actor auto-allow classifier:
//! role-variable expansion, root checks, and redirection targets.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use crate::hook_pi_deny_redirs::{
    is_dup_for_op, is_fd_dup_target, is_standalone_write_redir, split_fd_op, split_redir,
};
use crate::permit_cmd::deepest_canonical;

use super::AllowCtx;

/// Expand `$ROLE_SCRATCH_DIR/x`, `${ROLE_SCRATCH_DIR}/x`, `$TMPDIR/x`
/// and `${TMPDIR}/x` (and the bare forms) to the role's own directories.
/// Expansion is refused whenever the command line could reassign either
/// name (`AllowCtx::role_vars_stable`), so a shell shadow cannot make the
/// proof point at a different path than the shell uses.
pub(super) fn expand_role_vars<'a>(raw: &'a str, ctx: &AllowCtx<'_>) -> Cow<'a, str> {
    if !ctx.role_vars_stable {
        return Cow::Borrowed(raw);
    }
    let Some(rd) = ctx.role_dir else {
        return Cow::Borrowed(raw);
    };
    for (prefix, sub) in [
        ("$ROLE_SCRATCH_DIR", "scratch"),
        ("${ROLE_SCRATCH_DIR}", "scratch"),
        ("$TMPDIR", "tmp"),
        ("${TMPDIR}", "tmp"),
    ] {
        if raw == prefix {
            return Cow::Owned(rd.join(sub).to_string_lossy().into_owned());
        }
        if let Some(rest) = raw.strip_prefix(prefix).and_then(|s| s.strip_prefix('/')) {
            return Cow::Owned(rd.join(sub).join(rest).to_string_lossy().into_owned());
        }
    }
    Cow::Borrowed(raw)
}

pub(super) fn expand_words(args: &[String], ctx: &AllowCtx<'_>) -> Vec<String> {
    args.iter()
        .map(|a| expand_role_vars(a, ctx).into_owned())
        .collect()
}

pub(super) fn resolve_under(raw: &str, cwd: &Path, ctx: &AllowCtx<'_>) -> Option<PathBuf> {
    let expanded = expand_role_vars(raw, ctx);
    let s = expanded.as_ref();
    if s.is_empty() || s.contains(['$', '`', '\0', '{', '}']) {
        return None;
    }
    let glob_pos = s.find(['*', '?', '[']);
    let base_str = match glob_pos {
        Some(idx) => {
            if Path::new(&s[idx..])
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                return None;
            }
            match s[..idx].rfind('/') {
                Some(0) => "/",
                Some(slash) => &s[..slash],
                None => ".",
            }
        }
        None => s,
    };
    let joined = if base_str == "~" {
        ctx.home?.to_path_buf()
    } else if let Some(rest) = base_str.strip_prefix("~/") {
        ctx.home?.join(rest)
    } else if base_str.starts_with('~') {
        return None;
    } else if Path::new(base_str).is_absolute() {
        PathBuf::from(base_str)
    } else {
        cwd.join(base_str)
    };
    Some(deepest_canonical(&joined))
}

pub(super) fn inside_roots(raw: &str, cwd: &Path, roots: &[PathBuf], ctx: &AllowCtx<'_>) -> bool {
    // `-` is a literal file name for path operands, not stdin: proving it as
    // a root member would let a redirect or mutator create `./-` in place.
    if raw == "/dev/null" {
        return true;
    }
    resolve_under(raw, cwd, ctx).is_some_and(|canon| roots.iter().any(|r| canon.starts_with(r)))
}

fn strip_role_expansion(tail: &str) -> Option<&str> {
    for prefix in ["${ROLE_SCRATCH_DIR}", "${TMPDIR}"] {
        if let Some(rest) = tail.strip_prefix(prefix) {
            return Some(rest);
        }
    }
    for prefix in ["$ROLE_SCRATCH_DIR", "$TMPDIR"] {
        if let Some(rest) = tail.strip_prefix(prefix) {
            if rest
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return None;
            }
            return Some(rest);
        }
    }
    None
}

/// Fixed roles may expand only their own scratch/tmp variables. Any other
/// `$name`, `${name}` or backtick asks, so PATH/HOME secrets and `read`-set
/// shell variables cannot be smuggled into a later word.
pub(super) fn only_role_expansions(tokens: &[String]) -> bool {
    for token in tokens {
        let mut rest = token.as_str();
        while let Some(idx) = rest.find(['$', '`']) {
            if rest.as_bytes()[idx] == b'`' {
                return false;
            }
            let tail = &rest[idx..];
            let Some(after) = strip_role_expansion(tail) else {
                return false;
            };
            rest = after;
        }
    }
    true
}

pub(super) fn check_write_redirs(
    seg: &[String],
    raw: &[bool],
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    let mut i = 0usize;
    while i < seg.len() {
        let tok = seg[i].as_str();
        if !raw.get(i).copied().unwrap_or(true) {
            // A quoted `<`/`>` is a literal argument, not a redirection.
            i += 1;
            continue;
        }
        let (_, op) = split_fd_op(tok);
        if is_standalone_write_redir(tok) {
            let Some(target) = seg.get(i + 1) else {
                return false;
            };
            if !inside_roots(target, cwd, &ctx.write_roots, ctx) {
                return false;
            }
            i += 2;
            continue;
        }
        if op == ">&" {
            let Some(target) = seg.get(i + 1) else {
                return false;
            };
            let (fd, _) = split_fd_op(tok);
            let target_raw = raw.get(i + 1).copied().unwrap_or(true);
            if !is_dup_for_op(fd, op, target, target_raw)
                && !inside_roots(target, cwd, &ctx.write_roots, ctx)
            {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some((true, target)) = split_redir(tok)
            && !inside_roots(target, cwd, &ctx.write_roots, ctx)
        {
            return false;
        }
        i += 1;
    }
    true
}

/// Prove every input redirect target against the read roots. Returns
/// whether a file on the command's stdin was proven; heredoc and here-string
/// bodies are carried separately and never set this flag.
pub(super) fn check_read_redirs(
    seg: &[String],
    raw: &[bool],
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> Result<bool, ()> {
    let mut stdin_file = false;
    let mut i = 0usize;
    while i < seg.len() {
        let tok = seg[i].as_str();
        if !raw.get(i).copied().unwrap_or(true) {
            i += 1;
            continue;
        }
        let (_, op) = split_fd_op(tok);
        if op.starts_with("<<<") {
            i += if op == "<<<" { 2 } else { 1 };
            continue;
        }
        if op.starts_with("<<") {
            i += 1;
            continue;
        }
        if op == "<" {
            let target = seg.get(i + 1).ok_or(())?;
            if !inside_roots(target, cwd, &ctx.read_roots, ctx) {
                return Err(());
            }
            stdin_file = true;
            i += 2;
            continue;
        }
        if op == "<&" {
            let target = seg.get(i + 1).ok_or(())?;
            if !is_fd_dup_target(target) {
                return Err(());
            }
            i += 2;
            continue;
        }
        if let Some((false, target)) = split_redir(tok) {
            if !inside_roots(target, cwd, &ctx.read_roots, ctx) {
                return Err(());
            }
            stdin_file = true;
        }
        i += 1;
    }
    Ok(stdin_file)
}
