//! Shell command-line parsing for hook-based outward-action guards and `!` git aliases.

use std::path::{Path, PathBuf};

use backlot_model::event::PushPolicy;

use crate::cli::Env;
use crate::guard_git::{GitContext, classify_git};
use crate::guard_rules::{GuardMatch, GuardVerdict, cap_command, classify_with_context};
use crate::guard_shell_lex::split_shell_segments_checked;
use crate::guard_synth::{prefix_rule, skip_prefix_noise};
use crate::hook_pi_deny_redirs::{preprocess_redirs, strip_segment_redirs_with_subst};
use crate::shell_cli::{ShellScript, inline_script};

/// Inspect a shell command line and return the formatted command if refused or carded.
#[cfg(test)]
pub(crate) fn refused_command_line(line: &str) -> Option<String> {
    let env = Env::default();
    let policy = PushPolicy::default();
    match classify_command_line(line, &policy, Path::new("."), &env) {
        GuardVerdict::Allow => None,
        GuardVerdict::Card { command, .. }
        | GuardVerdict::RemoteCard { command, .. }
        | GuardVerdict::Refuse { command, .. } => Some(command),
    }
}

/// Classify a shell command line under the 3-way guard model.
pub(crate) fn classify_command_line(
    line: &str,
    policy: &PushPolicy,
    cwd: &Path,
    env: &Env,
) -> GuardVerdict {
    classify_command_line_with_ctx(line, &GitContext::bare(policy, cwd, env)).verdict
}

/// Classify a shell command line with full role/studio context, returning `GuardMatch`.
pub(crate) fn classify_command_line_with_ctx(line: &str, ctx: &GitContext<'_>) -> GuardMatch {
    classify_line_depth(line, 0, ctx.cwd, ctx)
}

fn classify_line_depth(line: &str, depth: usize, cwd: &Path, ctx: &GitContext<'_>) -> GuardMatch {
    let mut state = LineEvalState {
        allow_role_scratch: true,
        allow_tmpdir: true,
        home_stable: true,
        pending_init_dirs: ctx.pending_init_dirs.clone(),
    };
    classify_line_depth_state(line, depth, cwd, ctx, &mut state)
}

#[derive(Clone)]
struct LineEvalState {
    allow_role_scratch: bool,
    allow_tmpdir: bool,
    /// `HOME` is never assigned or mentioned bare anywhere in this line (or
    /// an enclosing one), so a `$HOME/...` prefix expands to the home path.
    home_stable: bool,
    pending_init_dirs: Vec<(PathBuf, PathBuf)>,
}

fn classify_line_depth_state(
    line: &str,
    depth: usize,
    cwd: &Path,
    ctx: &GitContext<'_>,
    state: &mut LineEvalState,
) -> GuardMatch {
    let preprocessed = match preprocess_redirs(line) {
        Ok(p) => p,
        Err(reason) => {
            return GuardMatch {
                verdict: GuardVerdict::Refuse {
                    command: cap_command(line),
                    rule: reason.into(),
                },
                argv: Vec::new(),
                spawn_cwd: cwd.to_path_buf(),
                effective_cwd: cwd.to_path_buf(),
            };
        }
    };
    let parsed = match split_shell_segments_checked(&preprocessed) {
        Ok(p) => p,
        Err(reason) => {
            return GuardMatch {
                verdict: GuardVerdict::Refuse {
                    command: cap_command(line),
                    rule: reason.into(),
                },
                argv: Vec::new(),
                spawn_cwd: cwd.to_path_buf(),
                effective_cwd: cwd.to_path_buf(),
            };
        }
    };

    let mut eff_cwd = cwd.to_path_buf();
    let mut best_card: Option<GuardMatch> = None;
    state.home_stable = state.home_stable && crate::guard_synth::home_stable(line);

    let mut consider = |m: GuardMatch| -> Option<GuardMatch> {
        match &m.verdict {
            GuardVerdict::Refuse { .. } => Some(m),
            GuardVerdict::RemoteCard { hosts, .. } => {
                match &mut best_card {
                    Some(GuardMatch {
                        verdict: GuardVerdict::RemoteCard { hosts: prev, .. },
                        ..
                    }) => {
                        let merged: std::collections::BTreeSet<String> =
                            prev.iter().chain(hosts.iter()).cloned().collect();
                        *prev = merged.into_iter().collect();
                    }
                    Some(GuardMatch {
                        verdict: GuardVerdict::Card { .. },
                        ..
                    }) => {
                        return Some(GuardMatch {
                            verdict: GuardVerdict::Refuse {
                                command: cap_command(line),
                                rule: "mixed outward and remote actions on one line".into(),
                            },
                            argv: m.argv,
                            spawn_cwd: m.spawn_cwd,
                            effective_cwd: m.effective_cwd,
                        });
                    }
                    None => best_card = Some(m),
                    _ => {}
                }
                None
            }
            GuardVerdict::Card { .. } => {
                match &best_card {
                    Some(GuardMatch {
                        verdict: GuardVerdict::RemoteCard { .. },
                        ..
                    }) => {
                        return Some(GuardMatch {
                            verdict: GuardVerdict::Refuse {
                                command: cap_command(line),
                                rule: "mixed outward and remote actions on one line".into(),
                            },
                            argv: m.argv,
                            spawn_cwd: m.spawn_cwd,
                            effective_cwd: m.effective_cwd,
                        });
                    }
                    None => best_card = Some(m),
                    _ => {}
                }
                None
            }
            GuardVerdict::Allow => None,
        }
    };

    let mut nested_base = state.clone();
    for (idx, seg) in parsed.segments.iter().enumerate() {
        let subst = parsed.subst.get(idx).map_or(&[][..], Vec::as_slice);
        let plain = parsed.plain_assign.get(idx).map_or(&[][..], Vec::as_slice);
        let raw = parsed.raw.get(idx).map_or(&[][..], Vec::as_slice);
        if let Ok((cmd, _, _, _, _)) = strip_segment_redirs_with_subst(seg, subst, plain, raw) {
            apply_segment_env_mutations(&cmd, &mut nested_base);
        }
    }
    if !parsed.nested.is_empty() && depth >= 4 {
        return GuardMatch {
            verdict: GuardVerdict::Refuse {
                command: cap_command(line),
                rule: "command nesting too deep".into(),
            },
            argv: Vec::new(),
            spawn_cwd: eff_cwd.clone(),
            effective_cwd: eff_cwd,
        };
    }

    let in_role =
        ctx.role_dir.is_some() || ctx.env.get("BACKLOT_ROLE").is_some_and(|s| !s.is_empty());
    let mut seg_cwds = Vec::with_capacity(parsed.segments.len());
    let mut seg_states = Vec::with_capacity(parsed.segments.len());

    for (idx, seg) in parsed.segments.iter().enumerate() {
        let seg_cwd = eff_cwd.clone();
        seg_cwds.push(seg_cwd.clone());
        for (ni, sub) in parsed.nested.iter().enumerate() {
            if parsed.nested_seg_idx.get(ni).copied().unwrap_or(0) != idx {
                continue;
            }
            let mut sub_state = state.clone();
            sub_state.allow_role_scratch =
                nested_base.allow_role_scratch && state.allow_role_scratch;
            sub_state.allow_tmpdir = nested_base.allow_tmpdir && state.allow_tmpdir;
            sub_state.home_stable = nested_base.home_stable && state.home_stable;
            let m = classify_line_depth_state(sub, depth + 1, &seg_cwd, ctx, &mut sub_state);
            if let Some(refused) = consider(m) {
                return refused;
            }
        }
        if seg.iter().any(|t| t.contains("BACKLOT_")) {
            return refuse_seg(seg, "touches BACKLOT_* environment", &eff_cwd);
        }
        let subst = parsed.subst.get(idx).map_or(&[][..], Vec::as_slice);
        let plain = parsed.plain_assign.get(idx).map_or(&[][..], Vec::as_slice);
        let raw = parsed.raw.get(idx).map_or(&[][..], Vec::as_slice);
        let (cmd, here_strings, cmd_subst, cmd_plain, cmd_raw) =
            match strip_segment_redirs_with_subst(seg, subst, plain, raw) {
                Ok(layout) => layout,
                Err(rule) => return refuse_seg(seg, rule, &eff_cwd),
            };
        if in_role {
            let role = ctx
                .env
                .get("BACKLOT_ROLE")
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    ctx.role_dir
                        .and_then(|d| d.file_name())
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                })
                .or(Some("role"));
            let noise = skip_prefix_noise(&cmd, &cmd_subst, &cmd_raw);
            if let Some(rule) = crate::proc_guard::check_segment_self_approval(&cmd[noise..], role)
            {
                return refuse_seg(seg, &rule, &eff_cwd);
            }
        }
        {
            let state_dir = ctx
                .role_dir
                .and_then(|rd| rd.parent().and_then(|p| p.parent()));
            if let Err(rule) = crate::protected_guard::check_protected_command_segment(
                seg,
                raw,
                std::slice::from_ref(&eff_cwd),
                ctx.work_area,
                state_dir,
                ctx.protected_paths,
            ) {
                return refuse_seg(seg, rule, &eff_cwd);
            }
        }
        if let Some(code) = interpreter_code(&cmd, &cmd_subst, &cmd_raw)
            && interpreter_code_names_server(&code)
        {
            return refuse_seg(seg, "server socket or queue write", &eff_cwd);
        }
        if interpreter_here_strings_name_server(&cmd, &cmd_subst, &cmd_raw, &here_strings) {
            return refuse_seg(seg, "server socket or queue write", &eff_cwd);
        }
        if let Some(m) = shell_here_string_guard(
            &cmd,
            &cmd_subst,
            &cmd_raw,
            &here_strings,
            depth,
            &eff_cwd,
            ctx,
            state,
        ) && let Some(refused) = consider(m)
        {
            return refused;
        }
        let m = eval_segment(
            &cmd,
            &cmd_subst,
            &cmd_plain,
            &cmd_raw,
            depth,
            &mut eff_cwd,
            ctx,
            state,
        );
        seg_states.push(state.clone());
        if let Some(refused) = consider(m) {
            return refused;
        }
    }

    for (ni, sub) in parsed.nested.iter().enumerate() {
        if parsed.nested_seg_idx.get(ni).copied().unwrap_or(0) >= parsed.segments.len() {
            let mut sub_state = nested_base.clone();
            let m = classify_line_depth_state(sub, depth + 1, &eff_cwd, ctx, &mut sub_state);
            if let Some(refused) = consider(m) {
                return refused;
            }
        }
    }

    for h in &parsed.heredocs {
        let h_cwd = seg_cwds.get(h.seg_idx).unwrap_or(&eff_cwd);
        let h_state = seg_states.get(h.seg_idx).unwrap_or(state);
        for idx in h.seg_idx..parsed.segments.len() {
            if parsed.pipe_ids[idx] != h.pipe_id {
                break;
            }
            let subst = parsed.subst.get(idx).map_or(&[][..], Vec::as_slice);
            let plain = parsed.plain_assign.get(idx).map_or(&[][..], Vec::as_slice);
            let raw = parsed.raw.get(idx).map_or(&[][..], Vec::as_slice);
            if let Some(m) = check_heredoc_target(
                &parsed.segments[idx],
                subst,
                plain,
                raw,
                h,
                depth,
                h_cwd,
                ctx,
                h_state,
            ) && let Some(refused) = consider(m)
            {
                return refused;
            }
        }
    }

    best_card.unwrap_or(GuardMatch {
        verdict: GuardVerdict::Allow,
        argv: Vec::new(),
        spawn_cwd: eff_cwd.clone(),
        effective_cwd: eff_cwd,
    })
}

/// Outcome of unwrapping leading env assignments and wrapper programs.
pub(crate) enum Unwrapped {
    Program(usize),
    NonExecuting,
}

/// Unwrap leading `NAME=VAL` assignments and wrapper programs (`env`,
/// `sshpass`, `timeout`, `nohup`, `nice`, `command`, `exec`, `time`,
/// `setsid`, `stdbuf`, and optionally `sudo`/`doas`/`pkexec`). Fails closed
/// on `xargs`, `env -S`/`--split-string`, `env -C`/`--chdir`, and unknown
/// wrapper options.
pub(crate) fn unwrap_command(
    seg: &[String],
    reject_env_clear: bool,
    include_privilege: bool,
) -> Result<Unwrapped, String> {
    let mut i = 0usize;
    while i < seg.len() {
        let tok = seg[i].as_str();
        if env_assign_name(tok, true).is_some() {
            i += 1;
            continue;
        }
        let base = tok.rsplit('/').next().unwrap_or(tok);
        match base {
            "env" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if f == "-" {
                        if reject_env_clear {
                            return Err("environment clearing (env -)".into());
                        }
                        i += 1;
                        continue;
                    }
                    if is_env_assign(f) {
                        i += 1;
                        continue;
                    }
                    if !f.starts_with('-') {
                        break;
                    }
                    if f.starts_with("--") {
                        if f == "--ignore-environment" {
                            if reject_env_clear {
                                return Err("environment clearing (env -i)".into());
                            }
                            i += 1;
                            continue;
                        }
                        if f == "--split-string" || f.starts_with("--split-string=") {
                            return Err("env --split-string is not allowed".into());
                        }
                        if f == "--chdir" || f.starts_with("--chdir=") {
                            return Err("env --chdir is not allowed".into());
                        }
                        if matches!(f, "--unset" | "--argv0") {
                            if i + 1 >= seg.len() {
                                return Err("env option missing argument".into());
                            }
                            i += 2;
                            continue;
                        }
                        if f.starts_with("--unset=")
                            || f.starts_with("--argv0=")
                            || matches!(f, "--null" | "--debug" | "--list-signal-handling")
                            || f.starts_with("--block-signal")
                            || f.starts_with("--default-signal")
                            || f.starts_with("--ignore-signal")
                        {
                            i += 1;
                            continue;
                        }
                        return Err("unsupported env option".into());
                    }
                    let mut chars = f[1..].chars().peekable();
                    let mut took_next = false;
                    while let Some(c) = chars.next() {
                        match c {
                            'i' => {
                                if reject_env_clear {
                                    return Err("environment clearing (env -i)".into());
                                }
                            }
                            'S' => return Err("env -S is not allowed".into()),
                            'C' => return Err("env -C is not allowed".into()),
                            'u' => {
                                if chars.peek().is_none() {
                                    if i + 1 >= seg.len() {
                                        return Err("env -u missing argument".into());
                                    }
                                    took_next = true;
                                }
                                break;
                            }
                            '0' | 'v' => {}
                            _ => return Err("unsupported env option".into()),
                        }
                    }
                    i += if took_next { 2 } else { 1 };
                }
            }
            "sshpass" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        return Err("unsupported sshpass option".into());
                    }
                    let mut chars = f[1..].chars().peekable();
                    let mut took_next = false;
                    while let Some(c) = chars.next() {
                        match c {
                            'e' | 'v' => {}
                            'p' | 'f' | 'd' | 'P' => {
                                if chars.peek().is_none() {
                                    if i + 1 >= seg.len() {
                                        return Err("sshpass option missing argument".into());
                                    }
                                    took_next = true;
                                }
                                break;
                            }
                            _ => return Err("unsupported sshpass option".into()),
                        }
                    }
                    i += if took_next { 2 } else { 1 };
                }
            }
            "timeout" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        if matches!(
                            f,
                            "--preserve-status"
                                | "--foreground"
                                | "--verbose"
                                | "--no-create-group"
                        ) {
                            i += 1;
                            continue;
                        }
                        if matches!(f, "--kill-after" | "--signal") {
                            if i + 1 >= seg.len() {
                                return Err("timeout option missing argument".into());
                            }
                            i += 2;
                            continue;
                        }
                        if f.starts_with("--kill-after=") || f.starts_with("--signal=") {
                            i += 1;
                            continue;
                        }
                        return Err("unsupported timeout option".into());
                    }
                    let mut chars = f[1..].chars().peekable();
                    let mut took_next = false;
                    while let Some(c) = chars.next() {
                        match c {
                            'v' | 'f' | 'p' => {}
                            'k' | 's' => {
                                if chars.peek().is_none() {
                                    if i + 1 >= seg.len() {
                                        return Err("timeout option missing argument".into());
                                    }
                                    took_next = true;
                                }
                                break;
                            }
                            _ => return Err("unsupported timeout option".into()),
                        }
                    }
                    i += if took_next { 2 } else { 1 };
                }
                if i < seg.len() {
                    // Skip the required <duration> operand before the wrapped command.
                    i += 1;
                }
            }
            "nice" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        if f == "--adjustment" {
                            if i + 1 >= seg.len() {
                                return Err("nice --adjustment missing argument".into());
                            }
                            i += 2;
                            continue;
                        }
                        if f.starts_with("--adjustment=") {
                            i += 1;
                            continue;
                        }
                        return Err("unsupported nice option".into());
                    }
                    // Legacy `-10` numeric niceness shorthand.
                    if f[1..].bytes().all(|b| b.is_ascii_digit()) {
                        i += 1;
                        continue;
                    }
                    let mut chars = f[1..].chars().peekable();
                    let took_next = match chars.next() {
                        Some('n') => {
                            if chars.peek().is_none() {
                                if i + 1 >= seg.len() {
                                    return Err("nice -n missing argument".into());
                                }
                                true
                            } else {
                                false
                            }
                        }
                        _ => return Err("unsupported nice option".into()),
                    };
                    i += if took_next { 2 } else { 1 };
                }
            }
            "command" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        return Err("unsupported command option".into());
                    }
                    if !f[1..].chars().all(|c| matches!(c, 'p' | 'v' | 'V')) {
                        return Err("unsupported command option".into());
                    }
                    if f[1..].contains('v') || f[1..].contains('V') {
                        return Ok(Unwrapped::NonExecuting);
                    }
                    i += 1;
                }
            }
            "exec" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        return Err("unsupported exec option".into());
                    }
                    let mut chars = f[1..].chars().peekable();
                    let mut took_next = false;
                    while let Some(c) = chars.next() {
                        match c {
                            'c' => {
                                if reject_env_clear {
                                    return Err("environment clearing (exec -c)".into());
                                }
                            }
                            'l' => {}
                            'a' => {
                                if chars.peek().is_none() {
                                    if i + 1 >= seg.len() {
                                        return Err("exec -a missing argument".into());
                                    }
                                    took_next = true;
                                }
                                break;
                            }
                            _ => return Err("unsupported exec option".into()),
                        }
                    }
                    i += if took_next { 2 } else { 1 };
                }
            }
            "nohup" => {
                i += 1;
                if let Some(f) = seg.get(i).map(String::as_str) {
                    if f == "--" {
                        i += 1;
                    } else if f.starts_with('-') && f != "-" {
                        return Err("unsupported nohup option".into());
                    }
                }
            }
            "time" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if f == "-p" {
                        i += 1;
                        continue;
                    }
                    if f.starts_with('-') && f != "-" {
                        return Err("unsupported time option".into());
                    }
                    break;
                }
            }
            "setsid" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        if matches!(f, "--ctty" | "--fork" | "--wait") {
                            i += 1;
                            continue;
                        }
                        return Err("unsupported setsid option".into());
                    }
                    if !f[1..].chars().all(|c| matches!(c, 'c' | 'f' | 'w')) {
                        return Err("unsupported setsid option".into());
                    }
                    i += 1;
                }
            }
            "stdbuf" => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        if matches!(f, "--input" | "--output" | "--error") {
                            if i + 1 >= seg.len() {
                                return Err("stdbuf option missing argument".into());
                            }
                            i += 2;
                            continue;
                        }
                        if f.starts_with("--input=")
                            || f.starts_with("--output=")
                            || f.starts_with("--error=")
                        {
                            i += 1;
                            continue;
                        }
                        return Err("unsupported stdbuf option".into());
                    }
                    let mut chars = f[1..].chars().peekable();
                    let took_next = match chars.next() {
                        Some('i' | 'o' | 'e') => {
                            if chars.peek().is_none() {
                                if i + 1 >= seg.len() {
                                    return Err("stdbuf option missing argument".into());
                                }
                                true
                            } else {
                                false
                            }
                        }
                        _ => return Err("unsupported stdbuf option".into()),
                    };
                    i += if took_next { 2 } else { 1 };
                }
            }
            "xargs" => return Err("xargs cannot be statically verified".into()),
            "sudo" if include_privilege => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if is_env_assign(f) {
                        i += 1;
                        continue;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        if matches!(
                            f,
                            "--user"
                                | "--group"
                                | "--other-user"
                                | "--host"
                                | "--prompt"
                                | "--close-from"
                                | "--command-timeout"
                        ) {
                            if i + 1 >= seg.len() {
                                return Err("sudo option missing argument".into());
                            }
                            i += 2;
                            continue;
                        }
                        if f.starts_with("--user=")
                            || f.starts_with("--group=")
                            || f.starts_with("--other-user=")
                            || f.starts_with("--host=")
                            || f.starts_with("--prompt=")
                            || f.starts_with("--close-from=")
                            || f.starts_with("--command-timeout=")
                            || f.starts_with("--preserve-env=")
                            || matches!(
                                f,
                                "--non-interactive"
                                    | "--preserve-env"
                                    | "--set-home"
                                    | "--reset-timestamp"
                                    | "--remove-timestamp"
                                    | "--background"
                                    | "--stdin"
                                    | "--askpass"
                                    | "--bell"
                            )
                        {
                            i += 1;
                            continue;
                        }
                        return Err("unsupported sudo option".into());
                    }
                    let mut chars = f[1..].chars().peekable();
                    let mut took_next = false;
                    while let Some(c) = chars.next() {
                        match c {
                            'n' | 'E' | 'H' | 'k' | 'K' | 'b' | 'S' | 'A' | 'B' | 'N' | 'P'
                            | 'v' => {}
                            'u' | 'g' | 'U' | 'h' | 'p' | 'C' | 'T' => {
                                if chars.peek().is_none() {
                                    if i + 1 >= seg.len() {
                                        return Err("sudo option missing argument".into());
                                    }
                                    took_next = true;
                                }
                                break;
                            }
                            _ => return Err("unsupported sudo option".into()),
                        }
                    }
                    i += if took_next { 2 } else { 1 };
                }
            }
            "doas" if include_privilege => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f.starts_with("--") {
                        return Err("unsupported doas option".into());
                    }
                    let mut chars = f[1..].chars().peekable();
                    let mut took_next = false;
                    while let Some(c) = chars.next() {
                        match c {
                            'n' => {}
                            'u' => {
                                if chars.peek().is_none() {
                                    if i + 1 >= seg.len() {
                                        return Err("doas -u missing argument".into());
                                    }
                                    took_next = true;
                                }
                                break;
                            }
                            _ => return Err("unsupported doas option".into()),
                        }
                    }
                    i += if took_next { 2 } else { 1 };
                }
            }
            "pkexec" if include_privilege => {
                i += 1;
                while i < seg.len() {
                    let f = seg[i].as_str();
                    if f == "--" {
                        i += 1;
                        break;
                    }
                    if !f.starts_with('-') || f == "-" {
                        break;
                    }
                    if f == "--user" {
                        if i + 1 >= seg.len() {
                            return Err("pkexec --user missing argument".into());
                        }
                        i += 2;
                        continue;
                    }
                    if f.starts_with("--user=")
                        || matches!(f, "--disable-internal-agent" | "--keep-cwd")
                    {
                        i += 1;
                        continue;
                    }
                    return Err("unsupported pkexec option".into());
                }
            }
            _ => return Ok(Unwrapped::Program(i)),
        }
    }
    Ok(Unwrapped::NonExecuting)
}

fn disable_named_var(name: &str, state: &mut LineEvalState) {
    match name {
        "ROLE_SCRATCH_DIR" => state.allow_role_scratch = false,
        "TMPDIR" => state.allow_tmpdir = false,
        _ => {}
    }
}

fn apply_post_unwrap_env_mutations(seg: &[String], prog_idx: usize, state: &mut LineEvalState) {
    let mut j = prog_idx;
    while j < seg.len() {
        if let Some(name) = env_assign_name(&seg[j], true) {
            disable_named_var(name, state);
            j += 1;
            continue;
        }
        break;
    }
    let Some(cmd) = seg.get(j) else {
        return;
    };
    let base = cmd.rsplit('/').next().unwrap_or(cmd);
    let rest = &seg[j + 1..];
    match base {
        "export" | "declare" | "local" | "typeset" | "readonly" => {
            let mut after_dd = false;
            for tok in rest {
                if !after_dd && tok == "--" {
                    after_dd = true;
                    continue;
                }
                if !after_dd && tok.starts_with('-') {
                    continue;
                }
                let name = tok.split_once('=').map_or(tok.as_str(), |(lhs, _)| {
                    lhs.strip_suffix('+').unwrap_or(lhs)
                });
                disable_named_var(name, state);
            }
        }
        "unset" => {
            let mut after_dd = false;
            for tok in rest {
                if !after_dd && tok == "--" {
                    after_dd = true;
                    continue;
                }
                if !after_dd && tok.starts_with('-') {
                    continue;
                }
                disable_named_var(tok, state);
            }
        }
        _ => {}
    }
}

/// A keyword or `builtin` token that a wrapper unwrapped onto is still
/// structure; unwrap past it and classify the command it runs.
pub(crate) fn is_unwrap_noise_word(tok: &str) -> bool {
    matches!(
        tok,
        "{" | "}"
            | "!"
            | "if"
            | "then"
            | "elif"
            | "else"
            | "do"
            | "while"
            | "until"
            | "for"
            | "case"
            | "select"
            | "coproc"
            | "function"
            | "builtin"
            | "["
            | "[["
    )
}

fn apply_segment_env_mutations(seg: &[String], state: &mut LineEvalState) {
    let prog_idx = match unwrap_command(seg, false, true) {
        Ok(Unwrapped::Program(idx)) => idx,
        Ok(Unwrapped::NonExecuting) | Err(_) => {
            update_line_state_prefix(seg, state);
            return;
        }
    };
    update_line_state_prefix(&seg[..prog_idx], state);
    apply_post_unwrap_env_mutations(seg, prog_idx, state);
}

fn cd_target(rest: &[String]) -> Option<&str> {
    let mut i = 0;
    while let Some(arg) = rest.get(i).map(String::as_str) {
        if arg == "--" {
            return rest.get(i + 1).map(String::as_str).filter(|s| *s != "-");
        }
        if arg.len() >= 2
            && arg.starts_with('-')
            && !arg.starts_with("--")
            && arg[1..].bytes().all(|b| matches!(b, b'L' | b'P' | b'e'))
        {
            i += 1;
            continue;
        }
        return (!arg.starts_with('-')).then_some(arg);
    }
    None
}

enum EnvArgNext {
    None,
    Skip,
    Unset,
}

fn env_short_option_trailing_arg_opt(tok: &str) -> Option<char> {
    if !tok.starts_with('-') || tok.starts_with("--") {
        return None;
    }
    let mut chars = tok[1..].chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, 'u' | 'C' | 'S') {
            return chars.peek().is_none().then_some(c);
        }
    }
    None
}

fn env_short_option_has_flag(tok: &str, flag: char) -> bool {
    if !tok.starts_with('-') || tok.starts_with("--") {
        return false;
    }
    for c in tok[1..].chars() {
        if c == flag {
            return true;
        }
        if matches!(c, 'u' | 'C' | 'S') {
            // Remaining characters belong to this option's attached value.
            return false;
        }
    }
    false
}

fn attached_u_value(tok: &str) -> Option<&str> {
    if !tok.starts_with('-') || tok.starts_with("--") {
        return None;
    }
    let bytes = tok.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'u' => return (i + 1 < bytes.len()).then(|| &tok[i + 1..]),
            b'C' | b'S' => return None,
            _ => i += 1,
        }
    }
    None
}

fn update_line_state_prefix(prefix: &[String], state: &mut LineEvalState) {
    let mut in_env = false;
    let mut arg_next = EnvArgNext::None;
    for tok in prefix {
        match arg_next {
            EnvArgNext::Skip => {
                arg_next = EnvArgNext::None;
                continue;
            }
            EnvArgNext::Unset => {
                disable_named_var(tok, state);
                arg_next = EnvArgNext::None;
                continue;
            }
            EnvArgNext::None => {}
        }
        if let Some(name) = env_assign_name(tok, true) {
            disable_named_var(name, state);
            continue;
        }
        let base = tok.rsplit('/').next().unwrap_or(tok);
        if !in_env {
            if base == "env" {
                in_env = true;
            }
            continue;
        }
        if tok == "--" {
            in_env = false;
            continue;
        }
        if tok == "-" || tok == "--ignore-environment" || env_short_option_has_flag(tok, 'i') {
            state.allow_role_scratch = false;
            state.allow_tmpdir = false;
        }
        if tok == "--split-string"
            || tok.starts_with("--split-string=")
            || env_short_option_has_flag(tok, 'S')
        {
            state.allow_role_scratch = false;
            state.allow_tmpdir = false;
            if tok == "--split-string" || env_short_option_trailing_arg_opt(tok) == Some('S') {
                arg_next = EnvArgNext::Skip;
            }
            continue;
        }
        if tok == "--unset" || env_short_option_trailing_arg_opt(tok) == Some('u') {
            arg_next = EnvArgNext::Unset;
            continue;
        }
        if let Some(v) = tok
            .strip_prefix("--unset=")
            .or_else(|| attached_u_value(tok))
        {
            disable_named_var(v, state);
            continue;
        }
        if matches!(tok.as_str(), "--chdir" | "--argv0")
            || env_short_option_trailing_arg_opt(tok) == Some('C')
        {
            arg_next = EnvArgNext::Skip;
            continue;
        }
        if !tok.starts_with('-') {
            in_env = false;
        }
    }
}

fn expand_var_prefix(raw: &str, name: &str, base: &Path) -> Option<String> {
    let bare = format!("${name}");
    let braced = format!("${{{name}}}");
    if raw == bare || raw == braced {
        return Some(base.to_string_lossy().into_owned());
    }
    let rest = raw
        .strip_prefix(&format!("{bare}/"))
        .or_else(|| raw.strip_prefix(&format!("{braced}/")))?;
    let mut out = base.to_string_lossy().into_owned();
    if !out.ends_with('/') {
        out.push('/');
    }
    out.push_str(rest);
    Some(out)
}

fn expand_known_path_var(raw: &str, ctx: &GitContext<'_>, state: &LineEvalState) -> String {
    if state.allow_role_scratch
        && let Some(role_dir) = ctx.role_dir
        && let Some(out) = expand_var_prefix(raw, "ROLE_SCRATCH_DIR", &role_dir.join("scratch"))
    {
        return out;
    }
    if state.allow_tmpdir
        && let Some(out) =
            expand_var_prefix(raw, "TMPDIR", &crate::guard_git::system_temp_root(ctx))
    {
        return out;
    }
    raw.to_string()
}

fn expand_git_path_args(
    args: &[String],
    ctx: &GitContext<'_>,
    state: &LineEvalState,
) -> Vec<String> {
    let exp = |s: &str| expand_known_path_var(s, ctx, state);
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0usize;
    let mut subcmd: Option<&str> = None;
    while i < args.len() {
        let s = args[i].as_str();
        if s == "--" {
            out.push(args[i].clone());
            out.extend(args[i + 1..].iter().cloned());
            return out;
        }
        if matches!(s, "-C" | "--git-dir" | "--work-tree") {
            out.push(args[i].clone());
            if let Some(next) = args.get(i + 1) {
                out.push(exp(next));
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(rest_c) = s.strip_prefix("-C") {
            out.push(format!("-C{}", exp(rest_c)));
            i += 1;
            continue;
        }
        if let Some(v) = s.strip_prefix("--git-dir=") {
            out.push(format!("--git-dir={}", exp(v)));
            i += 1;
            continue;
        }
        if let Some(v) = s.strip_prefix("--work-tree=") {
            out.push(format!("--work-tree={}", exp(v)));
            i += 1;
            continue;
        }
        if matches!(
            s,
            "-c" | "--exec-path"
                | "--namespace"
                | "--super-prefix"
                | "--config-env"
                | "--list-cmds"
        ) {
            out.push(args[i].clone());
            if let Some(next) = args.get(i + 1) {
                out.push(next.clone());
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if s.starts_with('-') {
            out.push(args[i].clone());
            i += 1;
            continue;
        }
        subcmd = Some(s);
        out.push(args[i].clone());
        i += 1;
        break;
    }
    let rest = &args[i..];
    match subcmd {
        Some("init") => {
            let mut after_dd = false;
            let mut skip_val = false;
            let mut expand_next = false;
            for a in rest {
                let s = a.as_str();
                if skip_val {
                    out.push(a.clone());
                    skip_val = false;
                    continue;
                }
                if expand_next {
                    out.push(exp(s));
                    expand_next = false;
                    continue;
                }
                if !after_dd {
                    if s == "--" {
                        after_dd = true;
                        out.push(a.clone());
                        continue;
                    }
                    if s == "--separate-git-dir" {
                        expand_next = true;
                        out.push(a.clone());
                        continue;
                    }
                    if let Some(v) = s.strip_prefix("--separate-git-dir=") {
                        out.push(format!("--separate-git-dir={}", exp(v)));
                        continue;
                    }
                    if matches!(
                        s,
                        "-b" | "--initial-branch"
                            | "--template"
                            | "--object-format"
                            | "--ref-format"
                    ) {
                        skip_val = true;
                        out.push(a.clone());
                        continue;
                    }
                    if s.starts_with('-') {
                        out.push(a.clone());
                        continue;
                    }
                }
                out.push(if s == "-" { a.clone() } else { exp(s) });
            }
        }
        Some("diff")
            if rest
                .iter()
                .take_while(|a| a.as_str() != "--")
                .any(|a| a == "--no-index") =>
        {
            let mut after_dd = false;
            let mut skip_pat = false;
            let mut expand_next = false;
            for a in rest {
                let s = a.as_str();
                if skip_pat {
                    out.push(a.clone());
                    skip_pat = false;
                    continue;
                }
                if expand_next {
                    out.push(exp(s));
                    expand_next = false;
                    continue;
                }
                if !after_dd {
                    if s == "--" {
                        after_dd = true;
                        out.push(a.clone());
                        continue;
                    }
                    if matches!(s, "-S" | "-G") {
                        skip_pat = true;
                        out.push(a.clone());
                        continue;
                    }
                    if s == "--output" {
                        expand_next = true;
                        out.push(a.clone());
                        continue;
                    }
                    if let Some(v) = s.strip_prefix("--output=") {
                        out.push(format!("--output={}", exp(v)));
                        continue;
                    }
                    if s.starts_with('-') {
                        out.push(a.clone());
                        continue;
                    }
                }
                out.push(if s == "-" || s == "/dev/null" {
                    a.clone()
                } else {
                    exp(s)
                });
            }
        }
        _ => out.extend(rest.iter().cloned()),
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn eval_segment(
    seg: &[String],
    subst: &[bool],
    plain: &[bool],
    raw: &[bool],
    depth: usize,
    eff_cwd: &mut PathBuf,
    ctx: &GitContext<'_>,
    state: &mut LineEvalState,
) -> GuardMatch {
    let in_role =
        ctx.role_dir.is_some() || ctx.env.get("BACKLOT_ROLE").is_some_and(|s| !s.is_empty());
    let mut start = 0usize;
    let i = loop {
        start += skip_prefix_noise(&seg[start..], &subst[start..], &raw[start..]);
        match unwrap_command(&seg[start..], in_role, true) {
            Ok(Unwrapped::Program(idx)) => {
                let abs = start + idx;
                update_line_state_prefix(&seg[..abs], state);
                if !subst.get(abs).copied().unwrap_or(false) && is_unwrap_noise_word(&seg[abs]) {
                    start = abs + skip_prefix_noise(&seg[abs..], &subst[abs..], &raw[abs..]).max(1);
                    continue;
                }
                break abs;
            }
            Ok(Unwrapped::NonExecuting) => {
                update_line_state_prefix(seg, state);
                return match prefix_rule(seg, subst, plain, None, state.home_stable) {
                    Some(rule) => refuse_seg(seg, rule, eff_cwd),
                    None => GuardMatch {
                        verdict: GuardVerdict::Allow,
                        argv: Vec::new(),
                        spawn_cwd: eff_cwd.clone(),
                        effective_cwd: eff_cwd.clone(),
                    },
                };
            }
            Err(rule) => return refuse_seg(seg, &rule, eff_cwd),
        }
    };
    if let Some(rule) = prefix_rule(seg, subst, plain, Some(i), state.home_stable) {
        // The shell can turn a variable, substitution or glob into the program
        // word or a wrapper operand after this layer lexed the line, so the
        // guard cannot know which program runs. An expanded `$HOME/` directory
        // prefix keeps a literal base name and is classified normally.
        return refuse_seg(seg, rule, eff_cwd);
    }
    let Some(cmd) = seg.get(i) else {
        return GuardMatch {
            verdict: GuardVerdict::Allow,
            argv: Vec::new(),
            spawn_cwd: eff_cwd.clone(),
            effective_cwd: eff_cwd.clone(),
        };
    };
    let base = cmd.rsplit('/').next().unwrap_or(cmd);
    if base == "tmux" && subst.iter().any(|&s| s) {
        // tmux expands its arguments after the guard saw them: a substitution
        // can add a `;` token or a `#(` format, so no expanded tmux segment is
        // a read-only query the guard can vouch for.
        return refuse_seg(seg, "tmux shell expansion", eff_cwd);
    }
    let rest = &seg[i + 1..];
    apply_post_unwrap_env_mutations(seg, i, state);
    if matches!(base, "rm" | "mv" | "ln") {
        state.pending_init_dirs.clear();
    }
    if base == "cd" {
        let target = cd_target(rest);
        if let Some(dir) = target {
            let expanded = expand_known_path_var(dir, ctx, state);
            if crate::guard_git::has_unsafe_path_token(&expanded) {
                *eff_cwd = PathBuf::from(crate::guard_git::UNEXPANDED_CD_CWD);
            } else {
                let p = Path::new(&expanded);
                *eff_cwd = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    eff_cwd.join(p)
                };
            }
        } else {
            // Bare `cd` (or `cd -`, `cd -L`, etc.) moves to an unknown directory outside scratch.
            *eff_cwd = PathBuf::from(crate::guard_git::UNEXPANDED_CD_CWD);
        }
        return GuardMatch {
            verdict: GuardVerdict::Allow,
            argv: Vec::new(),
            spawn_cwd: eff_cwd.clone(),
            effective_cwd: eff_cwd.clone(),
        };
    }
    match base {
        p if SHELLS.contains(&p) => eval_nested_shell(seg, p, rest, depth, eff_cwd, ctx, state),
        "eval" => {
            if depth >= 4 {
                refuse_seg(seg, "command nesting too deep", eff_cwd)
            } else {
                let eval_args = match rest.first().map(String::as_str) {
                    Some("--") => &rest[1..],
                    Some(flag) if flag.starts_with('-') && flag != "-" => {
                        return refuse_seg(seg, "unsupported eval option", eff_cwd);
                    }
                    _ => rest,
                };
                classify_line_depth_state(&eval_args.join(" "), depth + 1, eff_cwd, ctx, state)
            }
        }
        "git" => {
            let expanded_rest = expand_git_path_args(rest, ctx, state);
            let mut seg_ctx = ctx.clone();
            seg_ctx.cwd = eff_cwd;
            seg_ctx.pending_init_dirs = state.pending_init_dirs.clone();
            let (verdict, argv, cwd_used) = classify_git(&expanded_rest, &seg_ctx);
            if matches!(verdict, GuardVerdict::Allow) {
                let parsed_git = crate::guard_git_parse::parse_git_invocation(&expanded_rest);
                let git_eff = crate::guard_git_env::effective_cwd(eff_cwd, &parsed_git.c_dirs);
                if let Some(pair) =
                    crate::guard_git::pending_init_pair(&seg_ctx, &parsed_git, &git_eff)
                {
                    state.pending_init_dirs.push(pair);
                }
            }
            GuardMatch {
                verdict,
                argv,
                spawn_cwd: eff_cwd.clone(),
                effective_cwd: cwd_used,
            }
        }
        _ => {
            let mut seg_ctx = ctx.clone();
            seg_ctx.cwd = eff_cwd;
            classify_with_context(base, rest, "", &seg_ctx)
        }
    }
}

fn eval_nested_shell(
    seg: &[String],
    shell: &str,
    rest: &[String],
    depth: usize,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    state: &LineEvalState,
) -> GuardMatch {
    match inline_script(shell, rest) {
        ShellScript::Inline(script) => {
            if depth >= 4 {
                return refuse_seg(seg, "command nesting too deep", eff_cwd);
            }
            let mut child = state.clone();
            classify_line_depth_state(script, depth + 1, eff_cwd, ctx, &mut child)
        }
        ShellScript::None => GuardMatch {
            verdict: GuardVerdict::Allow,
            argv: Vec::new(),
            spawn_cwd: eff_cwd.to_path_buf(),
            effective_cwd: eff_cwd.to_path_buf(),
        },
        ShellScript::Unsupported => {
            let rule = if depth >= 4 {
                "command nesting too deep"
            } else {
                "unparseable shell options"
            };
            refuse_seg(seg, rule, eff_cwd)
        }
    }
}

fn env_assign_name(tok: &str, allow_append: bool) -> Option<&str> {
    let (lhs, _) = tok.split_once('=')?;
    let name = if allow_append {
        lhs.strip_suffix('+').unwrap_or(lhs)
    } else {
        lhs
    };
    let mut chars = name.chars();
    let first = chars.next()?;
    ((first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then_some(name)
}

fn is_env_assign(tok: &str) -> bool {
    env_assign_name(tok, false).is_some()
}

/// Programs whose inline code or stdin can reach the server's socket.
const INTERPRETERS: &[&str] = &[
    "python", "python3", "pypy", "pypy3", "node", "perl", "ruby", "deno", "bun", "php", "lua",
    "luajit",
];

fn is_interpreter(base: &str) -> bool {
    if INTERPRETERS.contains(&base) {
        return true;
    }
    for prefix in ["python", "pypy", "ruby", "perl", "php", "lua", "node"] {
        if let Some(rest) = base.strip_prefix(prefix)
            && !rest.is_empty()
            && rest.as_bytes()[0].is_ascii_digit()
            && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        {
            return true;
        }
    }
    false
}

/// Shells whose `-c` script, stdin script and here-strings the guard inspects.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ash", "ksh", "mksh"];

/// True when `line` parses cleanly, has no redirections/backgrounding/grouping,
/// every segment is a remote transport (`ssh`/`scp`/`rsync`) with at least one
/// resolved remote host or directory setup (`cd`), and at least one transport
/// segment is present. Host-less transports (`scp src dst`, `rsync -a src dst`,
/// `ssh -V`) are local or no-connection work and never qualify.
pub(crate) fn line_is_remote_only(line: &str) -> bool {
    let Ok(preprocessed) = preprocess_redirs(line) else {
        return false;
    };
    let Ok(parsed) = split_shell_segments_checked(&preprocessed) else {
        return false;
    };
    if parsed.backgrounded
        || parsed.has_group
        || !parsed.nested.is_empty()
        || !parsed.heredocs.is_empty()
        || parsed.segments.is_empty()
    {
        return false;
    }
    let mut saw_remote = false;
    for (seg_idx, seg) in parsed.segments.iter().enumerate() {
        let subst = parsed.subst.get(seg_idx).map_or(&[][..], Vec::as_slice);
        let plain = parsed
            .plain_assign
            .get(seg_idx)
            .map_or(&[][..], Vec::as_slice);
        let raw = parsed.raw.get(seg_idx).map_or(&[][..], Vec::as_slice);
        let Ok((cmd, here_strings, _, _, _)) =
            strip_segment_redirs_with_subst(seg, subst, plain, raw)
        else {
            return false;
        };
        if cmd.len() != seg.len()
            || !here_strings.is_empty()
            || seg
                .iter()
                .zip(raw.iter())
                .any(|(t, &r)| r && (t.contains('<') || t.contains('>')))
        {
            return false;
        }
        let Some(idx) = program_index(seg) else {
            return false;
        };
        let base = seg[idx].rsplit('/').next().unwrap_or(seg[idx].as_str());
        if crate::guard_remote::is_remote_transport_program(base) {
            if crate::guard_remote::transport_hosts(base, &seg[idx + 1..]).is_empty() {
                return false;
            }
            saw_remote = true;
        } else if base != "cd" {
            return false;
        }
    }
    saw_remote
}

/// The index of a segment's program, past env assignments and wrappers.
fn program_index(seg: &[String]) -> Option<usize> {
    match unwrap_command(seg, true, false) {
        Ok(Unwrapped::Program(i)) => (i < seg.len()).then_some(i),
        Ok(Unwrapped::NonExecuting) | Err(_) => None,
    }
}

/// Like `program_index`, but skips keywords, redirections and wrapper words
/// (`{`, `!`, `coproc`, `function`) before unwrapping, exactly as
/// `eval_segment` does. Here-string, heredoc and interpreter checks need the
/// same program word or a ``{ bash <<< '…'; }`` prefix hides it.
fn program_index_after_noise(seg: &[String], subst: &[bool], raw: &[bool]) -> Option<usize> {
    let mut start = 0usize;
    loop {
        start += skip_prefix_noise(&seg[start..], &subst[start..], &raw[start..]);
        if start >= seg.len() {
            return None;
        }
        match unwrap_command(&seg[start..], false, true) {
            Ok(Unwrapped::Program(idx)) => {
                let abs = start + idx;
                if !subst.get(abs).copied().unwrap_or(false) && is_unwrap_noise_word(&seg[abs]) {
                    start = abs + skip_prefix_noise(&seg[abs..], &subst[abs..], &raw[abs..]).max(1);
                    continue;
                }
                return (abs < seg.len()).then_some(abs);
            }
            Ok(Unwrapped::NonExecuting) | Err(_) => return None,
        }
    }
}

fn refuse_seg(seg: &[String], rule: &str, cwd: &Path) -> GuardMatch {
    GuardMatch {
        verdict: GuardVerdict::Refuse {
            command: cap_command(&seg.join(" ")),
            rule: rule.into(),
        },
        argv: seg.to_vec(),
        spawn_cwd: cwd.to_path_buf(),
        effective_cwd: cwd.to_path_buf(),
    }
}

#[allow(clippy::too_many_arguments)]
fn check_heredoc_target(
    seg: &[String],
    subst: &[bool],
    plain: &[bool],
    raw: &[bool],
    heredoc: &crate::guard_shell_lex::Heredoc,
    depth: usize,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    state: &LineEvalState,
) -> Option<GuardMatch> {
    let (cmd, _, cmd_subst, _, cmd_raw) =
        strip_segment_redirs_with_subst(seg, subst, plain, raw).ok()?;
    let idx = program_index_after_noise(&cmd, &cmd_subst, &cmd_raw)?;
    let base = cmd[idx].rsplit('/').next().unwrap_or(&cmd[idx]);
    if is_interpreter(base) {
        if heredoc.body.contains("BACKLOT_") {
            return Some(refuse_seg(seg, "touches BACKLOT_* environment", eff_cwd));
        }
        if interpreter_code_names_server(&heredoc.body) {
            return Some(refuse_seg(seg, "server socket or queue write", eff_cwd));
        }
    } else if SHELLS.contains(&base) || base == "eval" {
        if depth >= 4 {
            return Some(refuse_seg(seg, "command nesting too deep", eff_cwd));
        }
        let mut child = state.clone();
        let m = classify_line_depth_state(&heredoc.body, depth + 1, eff_cwd, ctx, &mut child);
        if !matches!(m.verdict, GuardVerdict::Allow) {
            return Some(m);
        }
    }
    None
}

fn inline_short_flags(base: &str) -> &'static [char] {
    if base.starts_with("python") || base.starts_with("pypy") {
        &['c']
    } else if base.starts_with("node") || base == "bun" {
        &['e', 'p']
    } else if base.starts_with("perl") {
        &['e', 'E']
    } else if base.starts_with("php") {
        &['r', 'R', 'B', 'E']
    } else if base.starts_with("ruby") || base.starts_with("lua") {
        &['e']
    } else {
        &['c', 'e']
    }
}

/// The code an interpreter segment runs inline (`-c`/`-e`/`-E`/`-p`/`-r`/`--eval`/`--print`
/// or a here-string). Heredocs are scanned directly via `parsed.heredocs`.
fn interpreter_code(seg: &[String], subst: &[bool], raw: &[bool]) -> Option<String> {
    let idx = program_index_after_noise(seg, subst, raw)?;
    let base = seg[idx].rsplit('/').next().unwrap_or(&seg[idx]);
    if !is_interpreter(base) {
        return None;
    }
    let short_flags = inline_short_flags(base);
    let args = &seg[idx + 1..];
    let mut snippets = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if base == "deno" && a == "eval" {
            snippets.push(args[i + 1..].join(" "));
            break;
        }
        if matches!(a, "--eval" | "--print") {
            snippets.push(args[i + 1..].join(" "));
            break;
        }
        if let Some(code) = a
            .strip_prefix("--eval=")
            .or_else(|| a.strip_prefix("--print="))
        {
            snippets.push(code.to_owned());
            if i + 1 < args.len() {
                snippets.push(args[i + 1..].join(" "));
            }
            i += 1;
            continue;
        }
        if a.starts_with('-') && !a.starts_with("--") && a.len() > 1 {
            let mut matched = false;
            for (off, ch) in a[1..].char_indices() {
                if short_flags.contains(&ch) {
                    let attached = &a[1 + off + ch.len_utf8()..];
                    if !attached.is_empty() {
                        snippets.push(attached.to_owned());
                    }
                    if i + 1 < args.len() {
                        snippets.push(args[i + 1..].join(" "));
                    }
                    matched = true;
                    break;
                }
            }
            if matched {
                break;
            }
        }
        if let Some(code) = a.strip_prefix("<<<") {
            snippets.push(if code.is_empty() {
                args[i + 1..].join(" ")
            } else {
                code.to_owned()
            });
            break;
        }
        i += 1;
    }
    (!snippets.is_empty()).then(|| snippets.join("\n"))
}

/// A here-string fed to a shell or `eval` is an inline script; classify it as
/// a command line instead of trusting the stripped program tokens.
#[allow(clippy::too_many_arguments)]
fn shell_here_string_guard(
    cmd: &[String],
    subst: &[bool],
    raw: &[bool],
    here_strings: &[String],
    depth: usize,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    state: &LineEvalState,
) -> Option<GuardMatch> {
    if here_strings.is_empty() {
        // A leaf shell without a here-string is not a nested script.
        return None;
    }
    let idx = program_index_after_noise(cmd, subst, raw)?;
    let base = cmd[idx].rsplit('/').next().unwrap_or(&cmd[idx]);
    if !(SHELLS.contains(&base) || base == "eval") {
        return None;
    }
    if depth >= 4 {
        return Some(refuse_seg(cmd, "command nesting too deep", eff_cwd));
    }
    for hs in here_strings {
        let mut child = state.clone();
        let m = classify_line_depth_state(hs, depth + 1, eff_cwd, ctx, &mut child);
        if !matches!(m.verdict, GuardVerdict::Allow) {
            return Some(m);
        }
    }
    None
}

/// A here-string feeding interpreter code is an inline script the stripped
/// command tokens no longer show.
fn interpreter_here_strings_name_server(
    cmd: &[String],
    subst: &[bool],
    raw: &[bool],
    here_strings: &[String],
) -> bool {
    let Some(idx) = program_index_after_noise(cmd, subst, raw) else {
        return false;
    };
    let base = cmd[idx].rsplit('/').next().unwrap_or(&cmd[idx]);
    is_interpreter(base)
        && here_strings
            .iter()
            .any(|code| interpreter_code_names_server(code))
}

/// Interpreter code that writes the person's queue or reaches the core
/// socket. Plain command words (`grep doc.set`, `git commit -m "doc.set: …"`)
/// never reach this check.
fn interpreter_code_names_server(code: &str) -> bool {
    if code.contains("plugin.backlot.req") || code.contains("doc.set") {
        return true;
    }
    let socket_dir = code.contains("herdr-core")
        && (code.contains(".sock")
            || code.contains("/run/user/")
            || code.contains("XDG_RUNTIME_DIR"));
    let socket_var = ["HC_SOCKET", "HC_TERMINAL_SOCKET"].iter().any(|var| {
        code.contains(var)
            && ["os.environ", "process.env", "$HC_", "ENV[", "getenv"]
                .iter()
                .any(|read| code.contains(read))
    });
    socket_dir || socket_var
}
