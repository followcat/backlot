//! Read-only `backlot` chain proof for the actor `cd` into a read root.
//!
//! Only a plain `cd <path>` segment followed by plain read-only `backlot`
//! segments, all joined with `&&`, unlocks a read-root `cd` for actors.
//! Anything else keeps the actor's older write-root-only `cd` proof.

use std::path::Path;

use crate::guard_shell_lex::{ParsedLine, SegSep};
use crate::hook_pi_deny_redirs::strip_segment_redirs_raw;

use super::AllowCtx;
use super::paths::{expand_words, resolve_under};

/// Only a plain bare `backlot` word is provable. The program takes its state
/// directory and caller identity from the environment, so a wrapper or
/// assignment prefix could silently retarget the read; and the shell expands
/// a substitution into a different argv after the argument proof has run.
pub(super) fn plain_invocation(first: &str, idx: usize, active: &[String], subst: &[bool]) -> bool {
    first == "backlot"
        && idx == 0
        && active.first().is_some_and(|arg| arg.as_str() == "backlot")
        && !subst.iter().any(|s| *s)
}

pub(super) fn is_read_chain(parsed: &ParsedLine, initial_cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    if parsed.backgrounded
        || parsed.has_group
        || !parsed.nested.is_empty()
        || !parsed.heredocs.is_empty()
        || parsed.segments.is_empty()
        || !parsed.seps.iter().all(|sep| *sep == SegSep::And)
    {
        return false;
    }
    let mut cur_cwd = initial_cwd.to_path_buf();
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
            let Some(next) = resolve_under(&cmd_toks[1], &cur_cwd, ctx) else {
                return false;
            };
            if !ctx.read_roots.iter().any(|root| next.starts_with(root)) {
                return false;
            }
            cur_cwd = next;
            continue;
        }
        if first != "backlot" {
            return false;
        }
        if crate::readonly_args_backlot::check_backlot(
            &expand_words(&cmd_toks[1..], ctx),
            &cur_cwd,
            &ctx.read_roots,
            ctx.home,
        )
        .is_err()
        {
            return false;
        }
        saw_backlot = true;
    }
    saw_backlot
}
