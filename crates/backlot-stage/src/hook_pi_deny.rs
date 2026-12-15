//! Fail-closed command denial and exact `[[checks]]` matching for `pi` pre-tool hooks.

use std::path::{Path, PathBuf};

use crate::guard_shell_lex::{Heredoc, SegSep, split_shell_segments_checked};
use crate::hook_pi_deny_cmds::{
    check_backlot, check_compgen, check_declare, check_export, check_tmux, inline_interp_snippets,
    is_deliver_seg, seg_program_base, unwrap_cmd_index_with_subst,
};
use crate::hook_pi_deny_paths::{
    DenyCtx, TrackedCwd, check_inline_code, check_state_target, check_token_paths, fold_lexical,
    has_server_indicator, quoted_deliver_heredoc, resolve_abs, role_var_target, role_vars_stable,
    seg_has_socket_hint,
};
use crate::hook_pi_deny_redirs::{
    is_dup_for_op, is_standalone_write_redir, preprocess_redirs, split_fd_op, split_redir,
    strip_segment_redirs_with_subst,
};
use crate::permit::is_actor;
use crate::shell_cli::{ShellScript, inline_script};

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
    check_hard_deny_in_cwd(cmd, role, work_area, work_area, state_dir)
}

/// Fail-closed hard-deny classifier with an explicit starting working directory
/// (`eff_cwd`), tracking `cd` transitions across segments so relative write
/// redirections cannot target `state_dir`.
pub(crate) fn check_hard_deny_in_cwd(
    cmd: &str,
    role: &str,
    eff_cwd: Option<&Path>,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
) -> Result<(), &'static str> {
    check_hard_deny_in_cwd_with_protected(cmd, role, eff_cwd, work_area, state_dir, &[])
}

/// Fail-closed hard-deny classifier with explicit `protected_paths` globs
/// enforced alongside studio-state and frozen-artifact immutability.
pub(crate) fn check_hard_deny_in_cwd_with_protected(
    cmd: &str,
    role: &str,
    eff_cwd: Option<&Path>,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    protected_paths: &[String],
) -> Result<(), &'static str> {
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from);
    check_hard_deny_inner(
        cmd,
        role,
        eff_cwd,
        work_area,
        state_dir,
        home.as_deref(),
        protected_paths,
    )
}

#[cfg(test)]
pub(crate) fn check_hard_deny_with_home(
    cmd: &str,
    role: &str,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    home: Option<&Path>,
) -> Result<(), &'static str> {
    check_hard_deny_inner(cmd, role, work_area, work_area, state_dir, home, &[])
}

fn check_hard_deny_inner(
    cmd: &str,
    role: &str,
    eff_cwd: Option<&Path>,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    home: Option<&Path>,
    protected_paths: &[String],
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
        protected_paths,
    };
    let cwds = TrackedCwd::from_initial(eff_cwd.or(work_area));
    check_cmd(cmd, 0, &ctx, true, &cwds)
}

fn check_cmd(
    cmd: &str,
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
    initial_cwds: &TrackedCwd,
) -> Result<(), &'static str> {
    if depth > MAX_DEPTH {
        return Err("command nesting too deep");
    }
    if cmd.trim().is_empty() {
        return Ok(());
    }
    let home_stable = home_stable && crate::guard_synth::home_stable(cmd);
    let child_ctx = DenyCtx {
        role: ctx.role,
        work_area: ctx.work_area,
        canon_work: ctx.canon_work,
        state_dir: ctx.state_dir,
        canon_state: ctx.canon_state,
        home: ctx.home,
        role_vars_stable: ctx.role_vars_stable && role_vars_stable(cmd),
        protected_paths: ctx.protected_paths,
    };
    let ctx = &child_ctx;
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
        check_cmd(nest, depth + 1, ctx, home_stable, initial_cwds)?;
    }
    let mut cur_cwds = initial_cwds.clone();
    let mut cwd_changed = false;
    for (idx, seg) in parsed.segments.iter().enumerate() {
        let subst = parsed.subst.get(idx).map_or(&[][..], Vec::as_slice);
        let plain = parsed.plain_assign.get(idx).map_or(&[][..], Vec::as_slice);
        let raw = parsed.raw.get(idx).map_or(&[][..], Vec::as_slice);
        let piped = parsed.seps.get(idx) == Some(&SegSep::Pipe)
            || (idx > 0 && parsed.seps.get(idx - 1) == Some(&SegSep::Pipe));
        let exact_cd = !parsed.has_group && !piped && parsed.seps.get(idx) == Some(&SegSep::And);
        if check_segment(
            seg,
            subst,
            plain,
            raw,
            depth,
            ctx,
            home_stable,
            &mut cur_cwds,
            exact_cd,
        )? {
            cwd_changed = true;
        }
        for h in parsed.heredocs.iter().filter(|h| h.seg_idx == idx) {
            check_heredoc(
                &parsed.segments,
                &parsed.subst,
                &parsed.plain_assign,
                &parsed.raw,
                &parsed.pipe_ids,
                cmd,
                h,
                depth,
                ctx,
                home_stable,
                &cur_cwds,
            )?;
        }
    }
    if cwd_changed {
        for nest in &parsed.nested {
            check_cmd(nest, depth + 1, ctx, home_stable, &cur_cwds)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn check_heredoc(
    segs: &[Vec<String>],
    substs: &[Vec<bool>],
    plains: &[Vec<bool>],
    raws: &[Vec<bool>],
    pipe_ids: &[usize],
    raw_cmd: &str,
    h: &Heredoc,
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
    cwds: &TrackedCwd,
) -> Result<(), &'static str> {
    let mut is_deliver = false;
    for idx in h.seg_idx..segs.len() {
        if pipe_ids[idx] != h.pipe_id {
            break;
        }
        let subst = substs.get(idx).map_or(&[][..], Vec::as_slice);
        let plain = plains.get(idx).map_or(&[][..], Vec::as_slice);
        let raw = raws.get(idx).map_or(&[][..], Vec::as_slice);
        let Some(prog) = seg_program_base(&segs[idx], subst, plain, raw) else {
            continue;
        };
        let prog = prog.as_str();
        if SHELLS.contains(&prog) || prog == "eval" {
            check_cmd(&h.body, depth + 1, ctx, home_stable, cwds)?;
        } else if INTERPRETERS.contains(&prog) || NET_TOOLS.contains(&prog) {
            check_inline_code(&h.body, ctx, cwds)?;
        } else if prog == "backlot" && is_deliver_seg(&segs[idx], subst, plain, raw) {
            is_deliver = true;
        }
    }
    let exempt = is_deliver && quoted_deliver_heredoc(raw_cmd, &h.body);
    if !exempt && h.body.contains("BACKLOT_") {
        return Err("touches BACKLOT_* environment");
    }
    Ok(())
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, p: PathBuf) {
    if !dirs.contains(&p) {
        dirs.push(p);
    }
}

fn resolve_cd_targets(
    target: &str,
    cwds: &TrackedCwd,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
) -> Option<Vec<PathBuf>> {
    if target.is_empty() || target == "-" {
        return None;
    }
    if let Some(private) = role_var_target(target, ctx) {
        let mut out = Vec::new();
        push_unique_dir(&mut out, fold_lexical(&private));
        if let Ok(phys) = resolve_abs(&private) {
            push_unique_dir(&mut out, phys);
        }
        return Some(out);
    }
    if target == "~" || target.starts_with("~/") {
        if !home_stable {
            return None;
        }
        let home = ctx
            .home
            .filter(|h| !h.as_os_str().is_empty() && h.is_absolute())?;
        let joined = match target.strip_prefix("~/").map(|r| r.trim_start_matches('/')) {
            Some(rest) if !rest.is_empty() => home.join(rest),
            _ => home.to_path_buf(),
        };
        let mut out = Vec::new();
        push_unique_dir(&mut out, fold_lexical(&joined));
        if let Ok(phys) = resolve_abs(&joined) {
            push_unique_dir(&mut out, phys);
        }
        return Some(out);
    }
    if target.starts_with('~') || target.contains(['$', '`', '*', '?', '[', '{', '}']) {
        return None;
    }
    let p = Path::new(target);
    if p.is_absolute() {
        let mut out = Vec::new();
        push_unique_dir(&mut out, fold_lexical(p));
        if let Ok(phys) = resolve_abs(p) {
            push_unique_dir(&mut out, phys);
        }
        return Some(out);
    }
    let bases: Vec<PathBuf> = match cwds {
        TrackedCwd::Known(dirs) if !dirs.is_empty() => dirs.clone(),
        TrackedCwd::Known(_) | TrackedCwd::Unknown => return None,
        TrackedCwd::Ambient => vec![std::env::current_dir().ok()?],
    };
    let mut out = Vec::new();
    for base in bases {
        let joined = base.join(p);
        push_unique_dir(&mut out, fold_lexical(&joined));
        if let Ok(phys) = resolve_abs(&joined) {
            push_unique_dir(&mut out, phys);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn advance_cwd(
    cwds: &mut TrackedCwd,
    base: &str,
    args: &[String],
    exact_cd: bool,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
) {
    if base == "popd" {
        *cwds = TrackedCwd::Unknown;
        return;
    }
    let mut i = 0usize;
    let mut after_dd = false;
    let mut positionals: Vec<&str> = Vec::new();
    while i < args.len() {
        let a = args[i].as_str();
        if !after_dd && a == "--" {
            after_dd = true;
        } else if !after_dd && a.starts_with('-') && a != "-" {
            if base == "cd" && a[1..].chars().all(|c| matches!(c, 'L' | 'P' | 'e')) {
                i += 1;
                continue;
            }
            if base == "pushd" && a == "-n" {
                i += 1;
                continue;
            }
            *cwds = TrackedCwd::Unknown;
            return;
        } else if !after_dd && base == "pushd" && a.starts_with('+') {
            *cwds = TrackedCwd::Unknown;
            return;
        } else {
            positionals.push(a);
        }
        i += 1;
    }
    let resolved = match (base, positionals.as_slice()) {
        ("cd", []) => resolve_cd_targets("~", cwds, ctx, home_stable),
        ("cd" | "pushd", [target]) => resolve_cd_targets(target, cwds, ctx, home_stable),
        _ => None,
    };
    let Some(next_dirs) = resolved else {
        *cwds = TrackedCwd::Unknown;
        return;
    };
    if exact_cd {
        *cwds = if next_dirs.len() <= 8 {
            TrackedCwd::Known(next_dirs)
        } else {
            TrackedCwd::Unknown
        };
        return;
    }
    let mut merged = match cwds {
        TrackedCwd::Known(dirs) => dirs.clone(),
        TrackedCwd::Ambient => match std::env::current_dir() {
            Ok(d) => vec![d],
            Err(_) => {
                *cwds = TrackedCwd::Unknown;
                return;
            }
        },
        TrackedCwd::Unknown => return,
    };
    for d in next_dirs {
        push_unique_dir(&mut merged, d);
    }
    *cwds = if merged.len() <= 8 {
        TrackedCwd::Known(merged)
    } else {
        TrackedCwd::Unknown
    };
}

#[allow(clippy::too_many_arguments)]
fn check_segment(
    seg: &[String],
    subst: &[bool],
    plain: &[bool],
    raw: &[bool],
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
    cwds: &mut TrackedCwd,
    exact_cd: bool,
) -> Result<bool, &'static str> {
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
            check_state_target(tok, ctx, cwds)?;
            prev_write_redir = false;
        }
        let raw_tok = raw.get(i).copied().unwrap_or(true);
        let (fd, op) = split_fd_op(tok);
        let non_dup_gt_amp = raw_tok
            && op == ">&"
            && seg.get(i + 1).is_some_and(|next| {
                !is_dup_for_op(fd, op, next, raw.get(i + 1).copied().unwrap_or(true))
            });
        if raw_tok && (is_standalone_write_redir(tok) || non_dup_gt_amp) {
            prev_write_redir = true;
            continue;
        }
        if !raw_tok {
            // Quoted or escaped text is an argument, not an operator.
            check_token_paths(tok, ctx, cwds)?;
        } else if let Some((write, target)) = split_redir(tok) {
            if write {
                check_state_target(target, ctx, cwds)?;
            }
            check_token_paths(target, ctx, cwds)?;
        } else {
            check_token_paths(tok, ctx, cwds)?;
        }
    }
    {
        let resolved_cwds: Vec<PathBuf> = match cwds {
            TrackedCwd::Known(dirs) => dirs.clone(),
            TrackedCwd::Ambient => ctx
                .work_area
                .map(|w| vec![w.to_path_buf()])
                .or_else(|| std::env::current_dir().ok().map(|d| vec![d]))
                .unwrap_or_default(),
            TrackedCwd::Unknown => ctx
                .work_area
                .map(|w| vec![w.to_path_buf()])
                .unwrap_or_default(),
        };
        crate::protected_guard::check_protected_command_segment(
            seg,
            raw,
            &resolved_cwds,
            ctx.work_area,
            ctx.state_dir,
            ctx.protected_paths,
        )?;
    }
    let (cmd, here_strings, cmd_subst, cmd_plain, _) =
        strip_segment_redirs_with_subst(seg, subst, plain, raw)?;
    for hs in &here_strings {
        if hs.contains("BACKLOT_") {
            return Err("touches BACKLOT_* environment");
        }
        for w in hs.split_whitespace() {
            check_token_paths(w, ctx, cwds)?;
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
            .map_or(Ok(false), Err);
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
        "export" => check_export(args).map(|()| false),
        "declare" | "typeset" => check_declare(args).map(|()| false),
        "set" => (!args.is_empty())
            .then_some(false)
            .ok_or("bare set exposes environment"),
        "compgen" => check_compgen(args).map(|()| false),
        "tmux" => check_tmux(args).map(|()| false),
        "cd" | "pushd" | "popd" => {
            advance_cwd(cwds, base, args, exact_cd && idx == 0, ctx, home_stable);
            Ok(true)
        }
        "eval" => {
            let eval_args = match args.first().map(String::as_str) {
                Some("--") => &args[1..],
                Some(first) if first.starts_with('-') => {
                    return Err("unparseable eval options");
                }
                _ => args,
            };
            check_cmd(&eval_args.join(" "), depth + 1, ctx, home_stable, cwds)?;
            for hs in &here_strings {
                check_cmd(hs, depth + 1, ctx, home_stable, cwds)?;
            }
            Ok(false)
        }
        "backlot" => check_backlot(args).map(|()| false),
        p if SHELLS.contains(&p) => {
            check_shell_args(p, args, depth, ctx, home_stable, cwds)?;
            for hs in &here_strings {
                check_cmd(hs, depth + 1, ctx, home_stable, cwds)?;
            }
            Ok(false)
        }
        p if INTERPRETERS.contains(&p) => {
            if has_server_indicator(&args.join(" ")) {
                return Err("server socket or queue write");
            }
            for snippet in inline_interp_snippets(args, p) {
                check_inline_code(&snippet, ctx, cwds)?;
            }
            for hs in &here_strings {
                check_inline_code(hs, ctx, cwds)?;
            }
            Ok(false)
        }
        p if NET_TOOLS.contains(&p) => {
            if args.iter().any(|a| has_server_indicator(a)) || has_server_indicator(&args.join(" "))
            {
                return Err("server socket or queue access");
            }
            for hs in &here_strings {
                check_inline_code(hs, ctx, cwds)?;
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn check_shell_args(
    shell: &str,
    args: &[String],
    depth: usize,
    ctx: &DenyCtx<'_>,
    home_stable: bool,
    cwds: &TrackedCwd,
) -> Result<(), &'static str> {
    match inline_script(shell, args) {
        ShellScript::Inline(script) => check_cmd(script, depth + 1, ctx, home_stable, cwds),
        ShellScript::None => Ok(()),
        ShellScript::Unsupported => Err("unparseable shell options"),
    }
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
