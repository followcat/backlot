//! Read-only `backlot` chain proof for the actor `cd` into a read root.
//!
//! Only a plain `cd <path>` segment followed by plain read-only `backlot`
//! segments, all joined with `&&`, unlocks a read-root `cd` for actors.
//! Anything else keeps the actor's older write-root-only `cd` proof.

use std::path::{Path, PathBuf};

use crate::guard_shell_lex::{ParsedLine, SegSep};
use crate::hook_pi_deny_redirs::strip_segment_redirs_raw;

pub(super) fn is_read_chain(
    parsed: &ParsedLine,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> bool {
    if parsed.backgrounded
        || parsed.has_group
        || !parsed.nested.is_empty()
        || !parsed.heredocs.is_empty()
        || parsed.segments.is_empty()
        || !parsed.seps.iter().all(|sep| *sep == SegSep::And)
    {
        return false;
    }
    let mut saw_backlot = false;
    for (idx, seg) in parsed.segments.iter().enumerate() {
        let raw = parsed.raw.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        let Ok((cmd_toks, _)) = strip_segment_redirs_raw(seg, raw) else {
            return false;
        };
        let Some(first) = cmd_toks.first().map(String::as_str) else {
            return false;
        };
        if first == "cd" {
            if cmd_toks.len() != 2 || cmd_toks[1].starts_with('-') {
                return false;
            }
            continue;
        }
        if first != "backlot"
            || crate::readonly_args_backlot::check_backlot(&cmd_toks[1..], cwd, roots, home)
                .is_err()
        {
            return false;
        }
        saw_backlot = true;
    }
    saw_backlot
}
