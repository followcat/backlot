//! Fd-duplication proofs for `>&` redirections, including bare `>&` targets
//! that bash writes as files.

use crate::guard_shell_lex::split_shell_segments_checked;

use super::{is_fd_dup_target, preprocess_redirs, split_fd_op};

/// Bare `>&` has no fd to duplicate: bash writes a file unless the target is
/// an unquoted fd number (or `-`). `<digits>-` is a move form only when an fd
/// prefix is present, and a quoted target is never an fd. Treating `>&'1-'`
/// as a duplication would let a redirect create a file in a read-only cwd.
pub(crate) fn is_bare_gt_amp_fd_dup(target: &str, target_raw: bool) -> bool {
    target_raw
        && (target == "-" || (!target.is_empty() && target.bytes().all(|b| b.is_ascii_digit())))
}

/// Whether `target` duplicates an fd instead of naming a write target.
/// Fd-prefixed `n>&digit`/`n>&digit-` keep bash's duplication and move forms,
/// but bash only reads `<digits>-` as a move while the target carries no
/// quote: `1>&'2-'` falls back to `&>file` and writes `./2-` in cwd.
pub(crate) fn is_dup_for_op(fd: &str, op: &str, target: &str, target_raw: bool) -> bool {
    if fd.is_empty() && op == ">&" {
        return is_bare_gt_amp_fd_dup(target, target_raw);
    }
    if target
        .strip_suffix('-')
        .filter(|digits| !digits.is_empty())
        .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
    {
        return target_raw;
    }
    is_fd_dup_target(target)
}

/// True when a command has a bare `>&` that bash writes as a file (quoted
/// target, `<digits>-` move form, or any non-fd word). The read-only
/// classifier removes quotes before it sees the token, so a quoted `'1'`
/// there is indistinguishable from `>&1`; the pi hook must skip that fast
/// path and let the write-root proof decide.
pub(crate) fn has_bare_gt_amp_file_target(cmd: &str) -> bool {
    fn scan(cmd: &str, depth: usize) -> bool {
        if depth > 6 {
            return false;
        }
        let Ok(preprocessed) = preprocess_redirs(cmd) else {
            return false;
        };
        let Ok(parsed) = split_shell_segments_checked(&preprocessed) else {
            return false;
        };
        if parsed.nested.iter().any(|nest| scan(nest, depth + 1)) {
            return true;
        }
        for (seg, raw) in parsed.segments.iter().zip(parsed.raw.iter()) {
            let mut i = 0usize;
            while i < seg.len() {
                if !raw.get(i).copied().unwrap_or(true) {
                    // A quoted `<`/`>` is a literal argument, not a redirection.
                    i += 1;
                    continue;
                }
                let (fd, op) = split_fd_op(seg[i].as_str());
                if fd.is_empty() && op == ">&" {
                    let Some(target) = seg.get(i + 1) else {
                        i += 1;
                        continue;
                    };
                    let target_raw = raw.get(i + 1).copied().unwrap_or(true);
                    if !is_dup_for_op(fd, op, target, target_raw) {
                        return true;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
        false
    }
    scan(cmd, 0)
}
