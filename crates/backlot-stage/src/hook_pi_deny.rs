//! Fail-closed command denial and exact `[[checks]]` matching for `pi` pre-tool hooks.

use std::path::Path;

use crate::guard_shell_lex::{Heredoc, split_shell_segments_checked};
use crate::hook_pi_deny_cmds::{
    check_backlot, check_compgen, check_declare, check_export, check_tmux, inline_interp_snippets,
    is_deliver_seg, seg_program_base, unwrap_cmd_index_with_subst,
};
use crate::hook_pi_deny_paths::{
    DenyCtx, check_inline_code, check_state_target, check_token_paths, has_server_indicator,
    quoted_deliver_heredoc, resolve_abs, role_vars_stable, seg_has_socket_hint,
};
use crate::hook_pi_deny_redirs::{
    is_fd_dup_target, is_standalone_write_redir, preprocess_redirs, split_fd_op, split_redir,
    strip_segment_redirs_with_subst,
};
use crate::permit::is_actor;

const MAX_DEPTH: usize = 6;
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ash", "ksh", "mksh"];
const INTERPRETERS: &[&str] = &[
    "python", "python3", "node", "perl", "ruby", "deno", "bun", "php", "lua",
];
const NET_TOOLS: &[&str] = &["nc", "ncat", "socat", "curl", "wget"];

/// True only when `cmd` is a single line exactly matching a declared `[[checks]]`
/// command for a writable actor (`actor-*`) or `director` (`!readonly && !is_audit`).
pub(crate) fn declared_check_allows(
    cmd: &str,
    checks: &[String],
    role: &str,
    readonly: bool,
    is_audit: bool,
) -> bool {
    if readonly || is_audit || !(is_actor(role) || role == "director") {
        return false;
    }
    if cmd.contains(['\n', '\r', '\0']) {
        return false;
    }
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    checks.iter().any(|rule| {
        !rule.contains(['\n', '\r', '\0']) && {
            let r = rule.trim();
            !r.is_empty() && trimmed == r
        }
    })
}

/// Fail-closed hard-deny classifier for `pi` shell commands.
pub(crate) fn check_hard_deny(
    cmd: &str,
    role: &str,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
) -> Result<(), &'static str> {
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from);
    check_hard_deny_inner(cmd, role, work_area, state_dir, home.as_deref())
}

#[cfg(test)]
pub(crate) fn check_hard_deny_with_home(
    cmd: &str,
    role: &str,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    home: Option<&Path>,
) -> Result<(), &'static str> {
    check_hard_deny_inner(cmd, role, work_area, state_dir, home)
}

fn check_hard_deny_inner(
    cmd: &str,
    role: &str,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    home: Option<&Path>,
) -> Result<(), &'static str> {
    if cmd.contains('\0') {
        return Err("command contains NUL byte");
    }
    let cw = work_area.and_then(|p| resolve_abs(p).ok());
    let cs = state_dir.and_then(|p| resolve_abs(p).ok());
    let ctx = DenyCtx {
        role,
        work_area,
        canon_work: cw.as_deref(),
        state_dir,
        canon_state: cs.as_deref(),
        home,
        role_vars_stable: role_vars_stable(cmd),
    };
    check_cmd(cmd, 0, &ctx, true)
}

fn check_cmd(
    cmd: &str,
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
) -> Result<(), &'static str> {
    if depth > MAX_DEPTH {
        return Err("command nesting too deep");
    }
    if cmd.trim().is_empty() {
        return Ok(());
    }
    let home_stable = home_stable && crate::guard_synth::home_stable(cmd);
    let preprocessed = preprocess_redirs(cmd).map_err(|e| {
        if e == "unparseable shell syntax" {
            "unparseable shell command"
        } else {
            e
        }
    })?;
    let parsed =
        split_shell_segments_checked(&preprocessed).map_err(|_| "unparseable shell command")?;
    for nest in &parsed.nested {
        if nest.contains("BACKLOT_") {
            return Err("touches BACKLOT_* environment");
        }
        if has_server_indicator(nest) {
            return Err("server socket or queue write");
        }
        check_cmd(nest, depth + 1, ctx, home_stable)?;
    }
    for (idx, seg) in parsed.segments.iter().enumerate() {
        let subst = parsed.subst.get(idx).map_or(&[][..], Vec::as_slice);
        let plain = parsed.plain_assign.get(idx).map_or(&[][..], Vec::as_slice);
        let raw = parsed.raw.get(idx).map_or(&[][..], Vec::as_slice);
        check_segment(seg, subst, plain, raw, depth, ctx, home_stable)?;
    }
    for h in &parsed.heredocs {
        check_heredoc(
            &parsed.segments,
            &parsed.pipe_ids,
            cmd,
            h,
            depth,
            ctx,
            home_stable,
        )?;
    }
    Ok(())
}

fn check_heredoc(
    segs: &[Vec<String>],
    pipe_ids: &[usize],
    raw_cmd: &str,
    h: &Heredoc,
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
) -> Result<(), &'static str> {
    let mut is_deliver = false;
    for idx in h.seg_idx..segs.len() {
        if pipe_ids[idx] != h.pipe_id {
            break;
        }
        let Some(prog) = seg_program_base(&segs[idx]) else {
            continue;
        };
        let prog = prog.as_str();
        if SHELLS.contains(&prog) || prog == "eval" {
            check_cmd(&h.body, depth + 1, ctx, home_stable)?;
        } else if INTERPRETERS.contains(&prog) || NET_TOOLS.contains(&prog) {
            check_inline_code(&h.body, ctx)?;
        } else if prog == "backlot" && is_deliver_seg(&segs[idx]) {
            is_deliver = true;
        }
    }
    let exempt = is_deliver && quoted_deliver_heredoc(raw_cmd, &h.body);
    if !exempt && h.body.contains("BACKLOT_") {
        return Err("touches BACKLOT_* environment");
    }
    Ok(())
}

fn check_segment(
    seg: &[String],
    subst: &[bool],
    plain: &[bool],
    raw: &[bool],
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
) -> Result<(), &'static str> {
    let mut prev_write_redir = false;
    for (i, tok) in seg.iter().enumerate() {
        if tok.contains("BACKLOT_") {
            return Err("touches BACKLOT_* environment");
        }
        if tok.contains("plugin.backlot.req")
            || tok.contains("HC_SOCKET")
            || tok.contains("HC_TERMINAL_SOCKET")
            || (tok.contains("herdr-core") && seg_has_socket_hint(seg))
        {
            return Err("server socket or queue access");
        }
        if prev_write_redir {
            check_state_target(tok, ctx)?;
            prev_write_redir = false;
        }
        let raw_tok = raw.get(i).copied().unwrap_or(true);
        let non_dup_gt_amp = raw_tok
            && split_fd_op(tok).1 == ">&"
            && seg.get(i + 1).is_some_and(|next| !is_fd_dup_target(next));
        if raw_tok && (is_standalone_write_redir(tok) || non_dup_gt_amp) {
            prev_write_redir = true;
            continue;
        }
        if !raw_tok {
            // Quoted or escaped text is an argument, not an operator.
            check_token_paths(tok, ctx)?;
        } else if let Some((write, target)) = split_redir(tok) {
            if write {
                check_state_target(target, ctx)?;
            }
            check_token_paths(target, ctx)?;
        } else {
            check_token_paths(tok, ctx)?;
        }
    }
    let (cmd, here_strings, cmd_subst, cmd_plain, _) =
        strip_segment_redirs_with_subst(seg, subst, plain, raw)?;
    for hs in &here_strings {
        if hs.contains("BACKLOT_") {
            return Err("touches BACKLOT_* environment");
        }
        for w in hs.split_whitespace() {
            check_token_paths(w, ctx)?;
        }
    }
    let idx = match unwrap_cmd_index_with_subst(&cmd, &cmd_subst)? {
        Some(idx) => idx,
        None => {
            // No program word: a wrapper whose only operand is a substitution
            // can still expand into the command the wrapper runs.
            return crate::guard_synth::prefix_rule(
                &cmd,
                &cmd_subst,
                &cmd_plain,
                None,
                home_stable,
            )
            .map_or(Ok(()), Err);
        }
    };
    if let Some(rule) =
        crate::guard_synth::prefix_rule(&cmd, &cmd_subst, &cmd_plain, Some(idx), home_stable)
    {
        // A variable, substitution or glob in the prefix can become the
        // program or a wrapper operand after this layer lexed the line. An
        // expanded `$HOME/` directory prefix keeps a literal base name.
        return Err(rule);
    }
    let prog = &cmd[idx];
    let base = prog.rsplit('/').next().unwrap_or(prog);
    let args = &cmd[idx + 1..];
    if base == "tmux" && subst.iter().any(|&s| s) {
        // tmux expands its arguments after the guard saw the lexed tokens, so
        // an expanded segment can smuggle a `;` sequence or a `#(` format.
        return Err("tmux shell expansion");
    }
    match base {
        "env" | "printenv" | "systemd-run" | "hc" | "sudo" | "su" | "doas" | "pkexec" => {
            Err("disallowed command")
        }
        "export" => check_export(args),
        "declare" | "typeset" => check_declare(args),
        "set" => (!args.is_empty())
            .then_some(())
            .ok_or("bare set exposes environment"),
        "compgen" => check_compgen(args),
        "tmux" => check_tmux(args),
        "eval" => {
            check_cmd(&args.join(" "), depth + 1, ctx, home_stable)?;
            for hs in &here_strings {
                check_cmd(hs, depth + 1, ctx, home_stable)?;
            }
            Ok(())
        }
        "backlot" => check_backlot(args, ctx.role),
        p if SHELLS.contains(&p) => {
            check_shell_args(args, depth, ctx, home_stable)?;
            for hs in &here_strings {
                check_cmd(hs, depth + 1, ctx, home_stable)?;
            }
            Ok(())
        }
        p if INTERPRETERS.contains(&p) => {
            if has_server_indicator(&args.join(" ")) {
                return Err("server socket or queue write");
            }
            for snippet in inline_interp_snippets(args, p) {
                check_inline_code(&snippet, ctx)?;
            }
            for hs in &here_strings {
                check_inline_code(hs, ctx)?;
            }
            Ok(())
        }
        p if NET_TOOLS.contains(&p) => {
            if args.iter().any(|a| has_server_indicator(a)) || has_server_indicator(&args.join(" "))
            {
                return Err("server socket or queue access");
            }
            for hs in &here_strings {
                check_inline_code(hs, ctx)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn check_shell_args(
    args: &[String],
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
) -> Result<(), &'static str> {
    let (mut i, mut saw_c, mut end_flags) = (0usize, false, false);
    while i < args.len() {
        let a = args[i].as_str();
        if !end_flags && a == "--" {
            if !saw_c {
                break;
            }
            end_flags = true;
            i += 1;
            continue;
        }
        if !end_flags
            && !a.starts_with("--")
            && (a.starts_with('-') || a.starts_with('+'))
            && a.len() > 1
        {
            let mut consume_opt = false;
            for (idx, ch) in a[1..].char_indices() {
                if matches!(ch, 'o' | 'O') {
                    consume_opt = a[1 + idx + 1..].is_empty();
                    break;
                }
                if a.starts_with('-') && ch == 'c' {
                    saw_c = true;
                }
            }
            i += if consume_opt { 2 } else { 1 };
            continue;
        }
        if saw_c && (end_flags || (!a.starts_with('-') && !a.starts_with('+'))) {
            check_cmd(a, depth + 1, ctx, home_stable)?;
            break;
        }
        i += 1;
    }
    Ok(())
}

fn read_balanced_brace_subst(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    mut out: Option<&mut String>,
    allow_single: bool,
) -> Result<(), &'static str> {
    let (mut in_s, mut in_d, mut esc) = (false, false, false);
    while let Some(c) = chars.next() {
        if let Some(b) = out.as_deref_mut() {
            b.push(c);
        }
        if esc {
            if matches!(c, '\n' | '\r') {
                return Err("unparseable shell syntax");
            }
            esc = false;
        } else if in_s {
            in_s = c != '\'';
        } else if (c == '$' || (allow_single && !in_d && matches!(c, '<' | '>')))
            && crate::hook_pi_deny_heredocs::starts_with_line_cont(chars)
        {
            return Err("unparseable shell syntax");
        } else if try_copy_subst(
            c,
            chars,
            out.as_deref_mut(),
            allow_single && !in_d,
            allow_single && !in_d,
        )? {
        } else if in_d {
            in_d = c != '"';
            esc = c == '\\';
        } else {
            match c {
                '$' if chars.peek() == Some(&'\'') => return Err("unparseable shell syntax"),
                '\'' | '"' | '\\' if !allow_single => return Err("unparseable shell syntax"),
                '\'' => in_s = true,
                '"' => in_d = true,
                '\\' => esc = true,
                '}' => return Ok(()),
                _ => {}
            }
        }
    }
    Err("unparseable shell syntax")
}

pub(super) fn try_copy_subst(
    c: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    mut out: Option<&mut String>,
    allow_proc: bool,
    allow_single: bool,
) -> Result<bool, &'static str> {
    if (c == '$' || (allow_proc && matches!(c, '<' | '>'))) && chars.peek() == Some(&'(') {
        chars.next();
        let sub = crate::hook_pi_deny_heredocs::read_balanced_subst(chars)?;
        if let Some(b) = out {
            b.push('(');
            b.push_str(&sub);
            b.push(')');
        }
        return Ok(true);
    }
    if c == '$' && chars.peek() == Some(&'{') {
        chars.next();
        if let Some(b) = out.as_deref_mut() {
            b.push('{');
        }
        read_balanced_brace_subst(chars, out, allow_single)?;
        return Ok(true);
    }
    if c == '`' {
        let sub = crate::hook_pi_deny_heredocs::read_balanced_backtick(chars)?;
        if let Some(b) = out {
            b.push_str(&sub);
            b.push('`');
        }
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
#[path = "hook_pi_deny_t34_tests.rs"]
mod t34_tests;
