//! Shell command-line parsing for hook-based outward-action guards and `!` git aliases.

use std::path::{Path, PathBuf};

use backlot_model::event::PushPolicy;

use crate::cli::Env;
use crate::guard_git::{GitContext, classify_git};
use crate::guard_rules::{GuardMatch, GuardVerdict, cap_command, classify_with_context};
use crate::guard_shell_lex::split_shell_segments_checked;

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
    let parsed = match split_shell_segments_checked(line) {
        Ok(p) => p,
        Err(reason) => {
            return GuardMatch {
                verdict: GuardVerdict::Refuse {
                    command: cap_command(line),
                    rule: reason.into(),
                },
                argv: Vec::new(),
                cwd: cwd.to_path_buf(),
            };
        }
    };

    let mut eff_cwd = cwd.to_path_buf();
    let mut best_card: Option<GuardMatch> = None;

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
                    None => best_card = Some(m),
                    _ => {}
                }
                None
            }
            GuardVerdict::Card { .. } => {
                if best_card.is_none() {
                    best_card = Some(m);
                }
                None
            }
            GuardVerdict::Allow => None,
        }
    };

    for sub in &parsed.nested {
        if depth < 4 {
            let m = classify_line_depth(sub, depth + 1, &eff_cwd, ctx);
            if let Some(refused) = consider(m) {
                return refused;
            }
        }
    }

    for seg in &parsed.segments {
        if seg.iter().any(|t| t.contains("BACKLOT_")) {
            return refuse_seg(seg, "touches BACKLOT_* environment", &eff_cwd);
        }
        if ctx.role_dir.is_some() || ctx.env.get("BACKLOT_ROLE").is_some_and(|s| !s.is_empty()) {
            let role = ctx.env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
            if let Some(rule) = crate::proc_guard::check_segment_self_approval(seg, role) {
                return refuse_seg(seg, &rule, &eff_cwd);
            }
        }
        if let Some(code) = interpreter_code(seg)
            && interpreter_code_names_server(&code)
        {
            return refuse_seg(seg, "server socket or queue write", &eff_cwd);
        }
        let m = eval_segment(seg, depth, &mut eff_cwd, ctx);
        if let Some(refused) = consider(m) {
            return refused;
        }
    }

    for h in &parsed.heredocs {
        for idx in h.seg_idx..parsed.segments.len() {
            if parsed.pipe_ids[idx] != h.pipe_id {
                break;
            }
            if let Some(m) = check_heredoc_target(&parsed.segments[idx], h, depth, &eff_cwd, ctx)
                && let Some(refused) = consider(m)
            {
                return refused;
            }
        }
    }

    best_card.unwrap_or(GuardMatch {
        verdict: GuardVerdict::Allow,
        argv: Vec::new(),
        cwd: eff_cwd,
    })
}

/// Outcome of unwrapping leading env assignments and wrapper programs.
pub(crate) enum Unwrapped {
    Program(usize),
    NonExecuting,
}

/// Unwrap leading `NAME=VAL` assignments and wrapper programs (`env`,
/// `sshpass`, `timeout`, `nohup`, `nice`, `command`, `exec`, `time`, and
/// optionally `sudo`/`doas`).
pub(crate) fn unwrap_command(
    seg: &[String],
    reject_env_clear: bool,
    include_privilege: bool,
) -> Result<Unwrapped, String> {
    let mut i = 0usize;
    while i < seg.len() {
        let tok = seg[i].as_str();
        if is_env_assign(tok) {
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
                    if is_env_assign(f) {
                        i += 1;
                        continue;
                    }
                    if reject_env_clear
                        && (f == "--ignore-environment"
                            || (f.starts_with('-') && !f.starts_with("--") && f[1..].contains('i')))
                    {
                        return Err("environment clearing (env -i)".into());
                    }
                    if matches!(
                        f,
                        "-u" | "--unset" | "-C" | "--chdir" | "-S" | "--split-string" | "--argv0"
                    ) {
                        i += 2;
                        continue;
                    }
                    if f.starts_with('-') {
                        i += 1;
                        continue;
                    }
                    break;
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
                    if matches!(f, "-p" | "-f" | "-d" | "-P") {
                        i += 2;
                        continue;
                    }
                    if f.starts_with('-') {
                        i += 1;
                        continue;
                    }
                    break;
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
                    if matches!(f, "-k" | "--kill-after" | "-s" | "--signal") {
                        i += 2;
                        continue;
                    }
                    if f.starts_with('-') {
                        i += 1;
                        continue;
                    }
                    break;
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
                    if matches!(f, "-n" | "--adjustment") {
                        i += 2;
                        continue;
                    }
                    if f.starts_with('-') {
                        i += 1;
                        continue;
                    }
                    break;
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
                    if f.starts_with('-')
                        && !f.starts_with("--")
                        && (f.contains('v') || f.contains('V'))
                    {
                        return Ok(Unwrapped::NonExecuting);
                    }
                    if f.starts_with('-') {
                        i += 1;
                        continue;
                    }
                    break;
                }
            }
            "nohup" | "exec" | "time" => {
                i += 1;
                while i < seg.len() && (seg[i] == "--" || seg[i] == "-p") {
                    let stop = seg[i] == "--";
                    i += 1;
                    if stop {
                        break;
                    }
                }
            }
            "sudo" | "doas" if include_privilege => {
                i += 1;
                while i < seg.len() && seg[i].starts_with('-') {
                    if matches!(seg[i].as_str(), "-u" | "-g" | "-k") {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            _ => return Ok(Unwrapped::Program(i)),
        }
    }
    Ok(Unwrapped::NonExecuting)
}

fn eval_segment(
    seg: &[String],
    depth: usize,
    eff_cwd: &mut PathBuf,
    ctx: &GitContext<'_>,
) -> GuardMatch {
    let i = match unwrap_command(seg, false, false) {
        Ok(Unwrapped::Program(idx)) => idx,
        Ok(Unwrapped::NonExecuting) => {
            return GuardMatch {
                verdict: GuardVerdict::Allow,
                argv: Vec::new(),
                cwd: eff_cwd.clone(),
            };
        }
        Err(rule) => return refuse_seg(seg, &rule, eff_cwd),
    };
    let Some(cmd) = seg.get(i) else {
        return GuardMatch {
            verdict: GuardVerdict::Allow,
            argv: Vec::new(),
            cwd: eff_cwd.clone(),
        };
    };
    let base = cmd.rsplit('/').next().unwrap_or(cmd);
    let rest = &seg[i + 1..];
    if base == "cd" {
        if let Some(dir) = rest.first()
            && !dir.starts_with('-')
        {
            let p = Path::new(dir);
            *eff_cwd = if p.is_absolute() {
                p.to_path_buf()
            } else {
                eff_cwd.join(p)
            };
        }
        return GuardMatch {
            verdict: GuardVerdict::Allow,
            argv: Vec::new(),
            cwd: eff_cwd.clone(),
        };
    }
    match base {
        "sh" | "bash" | "zsh" | "dash" | "ash" if depth < 4 => {
            eval_nested_shell(rest, depth + 1, eff_cwd, ctx)
        }
        "eval" if depth < 4 => classify_line_depth(&rest.join(" "), depth + 1, eff_cwd, ctx),
        "git" => {
            let mut seg_ctx = ctx.clone();
            seg_ctx.cwd = eff_cwd;
            let (verdict, argv, cwd_used) = classify_git(rest, &seg_ctx);
            GuardMatch {
                verdict,
                argv,
                cwd: cwd_used,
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
    rest: &[String],
    next_depth: usize,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> GuardMatch {
    let mut j = 0;
    while j < rest.len() {
        let arg = rest[j].as_str();
        if arg == "--" || !arg.starts_with('-') {
            break;
        }
        if arg == "-o" || arg == "+o" {
            j += 2;
            continue;
        }
        if !arg.starts_with("--")
            && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
            && arg.contains('c')
        {
            if let Some(script) = rest.get(j + 1) {
                return classify_line_depth(script, next_depth, eff_cwd, ctx);
            }
            break;
        }
        j += 1;
    }
    GuardMatch {
        verdict: GuardVerdict::Allow,
        argv: Vec::new(),
        cwd: eff_cwd.to_path_buf(),
    }
}

fn is_env_assign(tok: &str) -> bool {
    let Some((name, _)) = tok.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Programs whose inline code or stdin can reach the server's socket.
const INTERPRETERS: &[&str] = &[
    "python", "python3", "node", "perl", "ruby", "deno", "bun", "php", "lua",
];

/// True when `line` parses cleanly, every segment is a remote transport
/// (`ssh`/`scp`/`rsync`) or directory setup (`cd`), and at least one
/// remote transport segment is present.
pub(crate) fn line_is_remote_only(line: &str) -> bool {
    let Ok(parsed) = split_shell_segments_checked(line) else {
        return false;
    };
    if !parsed.nested.is_empty() || !parsed.heredocs.is_empty() || parsed.segments.is_empty() {
        return false;
    }
    let mut saw_remote = false;
    for seg in &parsed.segments {
        let Some(idx) = program_index(seg) else {
            continue;
        };
        let base = seg[idx].rsplit('/').next().unwrap_or(seg[idx].as_str());
        if crate::guard_remote::is_remote_transport_program(base) {
            saw_remote = true;
        } else if base != "cd" {
            return false;
        }
    }
    saw_remote
}

/// The index of a segment's program, past env assignments and wrappers.
fn program_index(seg: &[String]) -> Option<usize> {
    match unwrap_command(seg, false, false) {
        Ok(Unwrapped::Program(i)) => (i < seg.len()).then_some(i),
        Ok(Unwrapped::NonExecuting) | Err(_) => None,
    }
}

fn refuse_seg(seg: &[String], rule: &str, cwd: &Path) -> GuardMatch {
    GuardMatch {
        verdict: GuardVerdict::Refuse {
            command: cap_command(&seg.join(" ")),
            rule: rule.into(),
        },
        argv: seg.to_vec(),
        cwd: cwd.to_path_buf(),
    }
}

fn check_heredoc_target(
    seg: &[String],
    heredoc: &crate::guard_shell_lex::Heredoc,
    depth: usize,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> Option<GuardMatch> {
    let idx = program_index(seg)?;
    let base = seg[idx].rsplit('/').next().unwrap_or(&seg[idx]);
    if INTERPRETERS.contains(&base) {
        if heredoc.body.contains("BACKLOT_") {
            return Some(refuse_seg(seg, "touches BACKLOT_* environment", eff_cwd));
        }
        if interpreter_code_names_server(&heredoc.body) {
            return Some(refuse_seg(seg, "server socket or queue write", eff_cwd));
        }
    } else if matches!(base, "sh" | "bash" | "zsh" | "dash" | "ash" | "eval") && depth < 4 {
        let m = classify_line_depth(&heredoc.body, depth + 1, eff_cwd, ctx);
        if !matches!(m.verdict, GuardVerdict::Allow) {
            return Some(m);
        }
    }
    None
}

/// The code an interpreter segment runs inline (`-c`/`-e`/`--eval` or a here-string).
/// Heredocs are scanned directly via `parsed.heredocs`.
fn interpreter_code(seg: &[String]) -> Option<String> {
    let idx = program_index(seg)?;
    let base = seg[idx].rsplit('/').next().unwrap_or(&seg[idx]);
    if !INTERPRETERS.contains(&base) {
        return None;
    }
    let args = &seg[idx + 1..];
    for (i, a) in args.iter().enumerate() {
        if a == "--eval"
            || a == "-c"
            || a == "-e"
            || (a.starts_with('-')
                && !a.starts_with("--")
                && (a[1..].contains('c') || a[1..].contains('e')))
        {
            return Some(args[i + 1..].join(" "));
        }
        if let Some(code) = a.strip_prefix("<<<") {
            return Some(if code.is_empty() {
                args[i + 1..].join(" ")
            } else {
                code.to_owned()
            });
        }
    }
    None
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
