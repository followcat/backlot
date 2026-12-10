//! Hybrid auto-allow classifier for verified, writable hub `pi` task actors.
//!
//! Invoked only after all fail-closed hard-deny guards (`guard_shell`,
//! shell-syntax lexing, pinned cargo checks, and `hook_pi_deny`) have already
//! accepted the command. Routine work inside the actor's worktree and role
//! scratch/tmp directories proceeds without prompting, while network utilities,
//! environment dumps/probes, and writes or explicit reads escaping the allowed
//! roots continue to fall back to the interactive `ask` prompt.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use crate::guard_shell_lex::{SegSep, split_shell_segments_checked};
use crate::hook_pi_deny_cmds::{inline_interp_snippets, unwrap_cmd_index};
use crate::hook_pi_deny_paths::is_env_assign;
use crate::hook_pi_deny_redirs::{
    is_fd_dup_target, is_standalone_write_redir, preprocess_redirs, split_fd_op, split_redir,
    strip_segment_redirs,
};
use crate::permit_cmd::deepest_canonical;

const MAX_DEPTH: usize = 6;

const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ash", "ksh", "mksh"];
const INTERPRETERS: &[&str] = &[
    "python", "python3", "node", "perl", "ruby", "deno", "bun", "php", "lua",
];
const NET_TOOLS: &[&str] = &[
    "curl", "wget", "nc", "ncat", "netcat", "socat", "fetch", "http", "https", "xh", "ssh", "scp",
    "sftp", "rsync", "ftp", "lftp", "telnet", "dig", "nslookup", "nmap", "ping",
];
const MUTATING_PROGS: &[&str] = &[
    "rm", "rmdir", "mv", "cp", "chmod", "chown", "chgrp", "ln", "install", "truncate", "shred",
    "tee", "touch", "mkdir", "unzip", "zip", "patch",
];
const READ_PROGS: &[&str] = &[
    "ls",
    "find",
    "fd",
    "tree",
    "cat",
    "head",
    "tail",
    "less",
    "more",
    "rg",
    "grep",
    "stat",
    "du",
    "file",
    "wc",
    "sha256sum",
];
const ENV_SNIPPET_MARKERS: &[&str] = &[
    "os.environ",
    "os.getenv",
    "process.env",
    "ENV[",
    "ENV.",
    "%ENV",
    "/proc/",
];

struct AllowCtx<'a> {
    write_roots: Vec<PathBuf>,
    read_roots: Vec<PathBuf>,
    role_dir: Option<&'a Path>,
    home: Option<&'a Path>,
}

/// Return `true` when `cmd` may proceed without an interactive confirmation
/// prompt for a verified, writable, non-machine `actor-*` role running inside
/// `work_area`.
pub(super) fn should_auto_allow_actor_cmd(
    cmd: &str,
    eff_cwd: &Path,
    work_area: &Path,
    role_dir: Option<&Path>,
    read_roots_raw: &[PathBuf],
    home: Option<&Path>,
) -> bool {
    let canon_work = deepest_canonical(work_area);
    let canon_cwd = deepest_canonical(eff_cwd);
    if canon_work.parent().is_none() || !canon_cwd.starts_with(&canon_work) {
        return false;
    }
    let mut write_roots = vec![canon_work];
    if let Some(rd) = role_dir {
        for sub in ["tmp", "scratch"] {
            let root = deepest_canonical(&rd.join(sub));
            if root.parent().is_some() && !write_roots.contains(&root) {
                write_roots.push(root);
            }
        }
    }
    let mut read_roots = write_roots.clone();
    for raw in read_roots_raw {
        let root = deepest_canonical(raw);
        if root.parent().is_some() && !read_roots.contains(&root) {
            read_roots.push(root);
        }
    }
    let ctx = AllowCtx {
        write_roots,
        read_roots,
        role_dir,
        home,
    };
    cmd_safe(cmd, 0, &canon_cwd, &ctx)
}

fn expand_role_vars<'a>(raw: &'a str, role_dir: Option<&Path>) -> Cow<'a, str> {
    let Some(rd) = role_dir else {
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

fn resolve_under(
    raw: &str,
    cwd: &Path,
    role_dir: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let expanded = expand_role_vars(raw, role_dir);
    let s = expanded.as_ref();
    if s.is_empty() || s.contains(['$', '`', '\0']) {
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
        home?.to_path_buf()
    } else if let Some(rest) = base_str.strip_prefix("~/") {
        home?.join(rest)
    } else if base_str.starts_with('~') {
        return None;
    } else if Path::new(base_str).is_absolute() {
        PathBuf::from(base_str)
    } else {
        cwd.join(base_str)
    };
    Some(deepest_canonical(&joined))
}

fn inside_roots(raw: &str, cwd: &Path, roots: &[PathBuf], ctx: &AllowCtx<'_>) -> bool {
    if raw == "-" || raw == "/dev/null" {
        return true;
    }
    resolve_under(raw, cwd, ctx.role_dir, ctx.home)
        .is_some_and(|canon| roots.iter().any(|r| canon.starts_with(r)))
}

fn check_write_redirs(seg: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut i = 0usize;
    while i < seg.len() {
        let tok = seg[i].as_str();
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
            if !is_fd_dup_target(target) && !inside_roots(target, cwd, &ctx.write_roots, ctx) {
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

fn wrapper_prefix_safe(prefix: &[String], cwd: &mut PathBuf, ctx: &AllowCtx<'_>) -> bool {
    let mut i = 0usize;
    while i < prefix.len() {
        let tok = prefix[i].as_str();
        if matches!(tok, "-C" | "--chdir") {
            let Some(dir) = prefix.get(i + 1) else {
                return false;
            };
            let Some(next) = resolve_under(dir, cwd, ctx.role_dir, ctx.home) else {
                return false;
            };
            if !ctx.write_roots.iter().any(|r| next.starts_with(r)) {
                return false;
            }
            *cwd = next;
            i += 2;
            continue;
        }
        if let Some(dir) = tok.strip_prefix("--chdir=") {
            let Some(next) = resolve_under(dir, cwd, ctx.role_dir, ctx.home) else {
                return false;
            };
            if !ctx.write_roots.iter().any(|r| next.starts_with(r)) {
                return false;
            }
            *cwd = next;
        }
        i += 1;
    }
    true
}

fn unwrap_uv_run<'a>(
    tokens: &'a [String],
    cwd: &mut PathBuf,
    ctx: &AllowCtx<'_>,
) -> Option<&'a [String]> {
    if tokens.get(1).map(String::as_str) != Some("run") {
        return Some(tokens);
    }
    let mut i = 2usize;
    while let Some(arg) = tokens.get(i).map(String::as_str) {
        if arg == "--" {
            i += 1;
            break;
        }
        if !arg.starts_with('-') {
            break;
        }
        if matches!(arg, "--directory" | "--project") {
            let dir = tokens.get(i + 1)?;
            let next = resolve_under(dir, cwd, ctx.role_dir, ctx.home)?;
            if !ctx.write_roots.iter().any(|r| next.starts_with(r)) {
                return None;
            }
            if arg == "--directory" {
                *cwd = next;
            }
            i += 2;
            continue;
        }
        if let Some((flag, dir)) = arg.split_once('=')
            && matches!(flag, "--directory" | "--project")
        {
            let next = resolve_under(dir, cwd, ctx.role_dir, ctx.home)?;
            if !ctx.write_roots.iter().any(|r| next.starts_with(r)) {
                return None;
            }
            if flag == "--directory" {
                *cwd = next;
            }
            i += 1;
            continue;
        }
        if matches!(
            arg,
            "--with"
                | "--with-editable"
                | "--with-requirements"
                | "--extra"
                | "--group"
                | "--python"
                | "-p"
                | "--env-file"
                | "--package"
                | "--index"
                | "--index-url"
                | "--extra-index-url"
                | "-C"
        ) {
            tokens.get(i + 1)?;
            i += 2;
            continue;
        }
        i += 1;
    }
    Some(&tokens[i..])
}

fn ps_exposes_env(args: &[String]) -> bool {
    let mut expect_fmt = false;
    for a in args {
        let s = a.as_str();
        if expect_fmt {
            expect_fmt = false;
            if s.to_ascii_lowercase().contains("env") {
                return true;
            }
            continue;
        }
        if s == "--" {
            break;
        }
        if matches!(s, "-o" | "--format" | "-O") {
            expect_fmt = true;
            continue;
        }
        if let Some((_, v)) = s.split_once('=')
            && (s.starts_with("--format=") || s.starts_with("-o=") || s.starts_with("--sort="))
            && v.to_ascii_lowercase().contains("env")
        {
            return true;
        }
        if !s.starts_with('-') && s.contains('e') {
            return true;
        }
    }
    false
}

fn snippet_probes_env(snippet: &str) -> bool {
    ENV_SNIPPET_MARKERS.iter().any(|m| snippet.contains(m))
}

fn has_short_flag(args: &[String], needle: char) -> bool {
    for a in args {
        if a == "--" {
            break;
        }
        if a.starts_with('-') && !a.starts_with("--") && a[1..].contains(needle) {
            return true;
        }
    }
    false
}

fn check_mutating_operands(prog: &str, args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut skip_next = false;
    let mut check_next_write = false;
    let mut after_dd = false;
    let mut positionals: Vec<&str> = Vec::new();
    for a in args {
        let s = a.as_str();
        if check_next_write {
            check_next_write = false;
            if !inside_roots(s, cwd, &ctx.write_roots, ctx) {
                return false;
            }
            continue;
        }
        if skip_next {
            skip_next = false;
            continue;
        }
        if !after_dd && s == "--" {
            after_dd = true;
            continue;
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            if matches!(s, "-t" | "--target-directory" | "-o" | "--output")
                || (prog == "unzip" && s == "-d")
                || (prog == "patch" && matches!(s, "-d" | "-r"))
            {
                check_next_write = true;
                continue;
            }
            if let Some((flag, val)) = s.split_once('=')
                && matches!(
                    flag,
                    "--target-directory"
                        | "--output"
                        | "--directory"
                        | "--tmpdir"
                        | "--reject-file"
                )
                && !inside_roots(val, cwd, &ctx.write_roots, ctx)
            {
                return false;
            }
            if (matches!(prog, "mkdir" | "install") && matches!(s, "-m" | "--mode"))
                || (prog == "install" && matches!(s, "-o" | "-g" | "--owner" | "--group"))
                || (prog == "truncate" && matches!(s, "-s" | "--size"))
                || (prog == "shred" && matches!(s, "-n" | "--iterations" | "-s" | "--size"))
                || (prog == "patch" && matches!(s, "-p" | "--strip" | "-i" | "--input"))
                || (matches!(prog, "cp" | "mv" | "ln") && matches!(s, "-S" | "--suffix"))
            {
                skip_next = true;
            }
            continue;
        }
        positionals.push(s);
    }
    let skip_first = usize::from(
        matches!(prog, "chmod" | "chown" | "chgrp")
            && !args.iter().any(|a| a.starts_with("--reference=")),
    );
    let paths = positionals.get(skip_first..).unwrap_or_default();
    if matches!(prog, "cp" | "ln") && paths.len() >= 2 {
        let (sources, dests) = paths.split_at(paths.len() - 1);
        return sources
            .iter()
            .all(|p| inside_roots(p, cwd, &ctx.read_roots, ctx))
            && dests
                .iter()
                .all(|p| inside_roots(p, cwd, &ctx.write_roots, ctx));
    }
    paths
        .iter()
        .all(|p| inside_roots(p, cwd, &ctx.write_roots, ctx))
}

fn check_tar(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut mutating = false;
    let mut target_dir = cwd.to_path_buf();
    let mut archive: Option<&str> = None;
    let mut i = 0usize;
    let mut after_dd = false;
    while i < args.len() {
        let s = args[i].as_str();
        if !after_dd && s == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !after_dd && i == 0 && !s.starts_with('-') {
            mutating |= s.chars().any(|c| matches!(c, 'c' | 'x' | 'r' | 'u'));
            if s.contains('f') {
                archive = args.get(1).map(String::as_str);
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if !after_dd && s.starts_with('-') {
            if matches!(
                s,
                "--create" | "--extract" | "--get" | "--append" | "--update" | "--delete"
            ) || (!s.starts_with("--")
                && s[1..].chars().any(|c| matches!(c, 'c' | 'x' | 'r' | 'u')))
            {
                mutating = true;
            }
            if matches!(s, "-C" | "--directory") {
                let Some(dir) = args.get(i + 1) else {
                    return false;
                };
                let Some(next) = resolve_under(dir, cwd, ctx.role_dir, ctx.home) else {
                    return false;
                };
                target_dir = next;
                i += 2;
                continue;
            }
            if let Some(dir) = s.strip_prefix("--directory=") {
                let Some(next) = resolve_under(dir, cwd, ctx.role_dir, ctx.home) else {
                    return false;
                };
                target_dir = next;
                i += 1;
                continue;
            }
            if matches!(s, "-f" | "--file") || (!s.starts_with("--") && s.ends_with('f')) {
                archive = args.get(i + 1).map(String::as_str);
                i += 2;
                continue;
            }
            if let Some(file) = s.strip_prefix("--file=") {
                archive = Some(file);
            }
            i += 1;
            continue;
        }
        if mutating
            && (s.starts_with('/')
                || Path::new(s)
                    .components()
                    .any(|c| matches!(c, Component::ParentDir)))
        {
            return false;
        }
        i += 1;
    }
    if !mutating {
        return true;
    }
    ctx.write_roots.iter().any(|r| target_dir.starts_with(r))
        && archive.is_none_or(|f| inside_roots(f, cwd, &ctx.write_roots, ctx))
}

fn check_shell_invocation(
    args: &[String],
    here_strings: &[String],
    heredocs: &[&str],
    depth: usize,
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    let mut i = 0usize;
    let mut dash_c = false;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            i += 1;
            break;
        }
        if a.starts_with('-') && !a.starts_with("--") && a.len() > 1 {
            if a[1..].contains('c') {
                dash_c = true;
            }
            if a == "-o" || a == "+o" {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        break;
    }
    if dash_c {
        let Some(script) = args.get(i) else {
            return false;
        };
        if !cmd_safe(script, depth + 1, cwd, ctx) {
            return false;
        }
    } else if let Some(script_path) = args.get(i)
        && !inside_roots(script_path, cwd, &ctx.read_roots, ctx)
    {
        return false;
    }
    here_strings
        .iter()
        .map(String::as_str)
        .chain(heredocs.iter().copied())
        .all(|body| cmd_safe(body, depth + 1, cwd, ctx))
}

fn check_interpreter(
    prog: &str,
    args: &[String],
    here_strings: &[String],
    heredocs: &[&str],
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    for snippet in inline_interp_snippets(args, prog) {
        if snippet_probes_env(&snippet) {
            return false;
        }
    }
    for body in here_strings
        .iter()
        .map(String::as_str)
        .chain(heredocs.iter().copied())
    {
        if snippet_probes_env(body) {
            return false;
        }
    }
    let has_inline = matches!(prog, "python" | "python3")
        && (has_short_flag(args, 'c') || has_short_flag(args, 'm'))
        || !matches!(prog, "python" | "python3")
            && (has_short_flag(args, 'e')
                || has_short_flag(args, 'E')
                || args.iter().any(|a| matches!(a.as_str(), "--eval" | "eval")));
    if matches!(prog, "perl" | "ruby") && has_short_flag(args, 'i') {
        let start = if has_inline { 1 } else { 0 };
        let positionals: Vec<&str> = args
            .iter()
            .filter(|a| !a.starts_with('-'))
            .skip(start)
            .map(String::as_str)
            .collect();
        if !positionals
            .iter()
            .all(|p| inside_roots(p, cwd, &ctx.write_roots, ctx))
        {
            return false;
        }
    }
    if !has_inline {
        let mut after_dd = false;
        let mut skip_next = false;
        for a in args {
            let s = a.as_str();
            if skip_next {
                skip_next = false;
                continue;
            }
            if !after_dd && s == "--" {
                after_dd = true;
                continue;
            }
            if !after_dd && s.starts_with('-') && s != "-" {
                if matches!(s, "-W" | "-X" | "-I" | "-r" | "--require" | "--import") {
                    skip_next = true;
                }
                continue;
            }
            if matches!(prog, "deno" | "bun")
                && matches!(s, "run" | "test" | "check" | "lint" | "fmt")
            {
                continue;
            }
            return inside_roots(s, cwd, &ctx.read_roots, ctx);
        }
    }
    true
}

fn check_explicit_read_paths(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut after_dd = false;
    for a in args {
        let s = a.as_str();
        if !after_dd && s == "--" {
            after_dd = true;
            continue;
        }
        if !after_dd && s.starts_with('-') {
            continue;
        }
        let explicit_escape = s.starts_with(['/', '~'])
            || Path::new(s)
                .components()
                .any(|c| matches!(c, Component::ParentDir));
        if explicit_escape && !inside_roots(s, cwd, &ctx.read_roots, ctx) {
            return false;
        }
    }
    true
}

fn check_sed_inplace(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut inplace = false;
    let mut has_script_flag = false;
    let mut skip_flag: Option<&str> = None;
    let mut after_dd = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut script_files: Vec<&str> = Vec::new();
    for a in args {
        let s = a.as_str();
        if let Some(flag) = skip_flag.take() {
            if matches!(flag, "-f" | "--file") {
                script_files.push(s);
            }
            continue;
        }
        if !after_dd && s == "--" {
            after_dd = true;
            continue;
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            if s == "--in-place" || s.starts_with("--in-place=") {
                inplace = true;
            } else if matches!(s, "-e" | "--expression" | "-f" | "--file") {
                has_script_flag = true;
                skip_flag = Some(s);
            } else if let Some(path) = s.strip_prefix("--file=") {
                has_script_flag = true;
                script_files.push(path);
            } else if s.starts_with("--expression=") {
                has_script_flag = true;
            } else if let Some(rest) = s.strip_prefix("-f") {
                has_script_flag = true;
                script_files.push(rest);
            } else if s.starts_with("-e") {
                has_script_flag = true;
            } else if !s.starts_with("--") && s[1..].contains('i') {
                inplace = true;
            }
            continue;
        }
        positionals.push(s);
    }
    if skip_flag.is_some() {
        return false;
    }
    if !script_files
        .iter()
        .all(|p| inside_roots(p, cwd, &ctx.read_roots, ctx))
    {
        return false;
    }
    let files = positionals
        .get(usize::from(!has_script_flag)..)
        .unwrap_or_default();
    let target_roots = if inplace {
        &ctx.write_roots
    } else {
        &ctx.read_roots
    };
    files
        .iter()
        .all(|p| *p == "-" || inside_roots(p, cwd, target_roots, ctx))
}

fn check_segment(
    seg: &[String],
    heredocs: &[&str],
    depth: usize,
    cwd: &mut PathBuf,
    allow_cd_advance: bool,
    ctx: &AllowCtx<'_>,
) -> bool {
    let mut seg_cwd = cwd.clone();
    if !check_write_redirs(seg, &seg_cwd, ctx) {
        return false;
    }
    let Ok((cmd_toks, here_strings)) = strip_segment_redirs(seg) else {
        return false;
    };
    if cmd_toks.is_empty() {
        return true;
    }
    let Ok(idx_opt) = unwrap_cmd_index(&cmd_toks) else {
        return false;
    };
    let Some(idx) = idx_opt else {
        return cmd_toks.iter().all(|t| is_env_assign(t));
    };
    if !wrapper_prefix_safe(&cmd_toks[..idx], &mut seg_cwd, ctx) {
        return false;
    }
    let mut active = &cmd_toks[idx..];
    if active
        .first()
        .map(|t| t.rsplit('/').next().unwrap_or(t.as_str()))
        == Some("uv")
    {
        let Some(rest) = unwrap_uv_run(active, &mut seg_cwd, ctx) else {
            return false;
        };
        if rest.is_empty() {
            return true;
        }
        active = rest;
    }
    let prog = active[0].rsplit('/').next().unwrap_or(active[0].as_str());
    let args = &active[1..];
    if prog == "cd" {
        let Some(target) = args.first().map(String::as_str) else {
            return false;
        };
        if args.len() != 1 || target.starts_with('-') {
            return false;
        }
        let Some(next) = resolve_under(target, &seg_cwd, ctx.role_dir, ctx.home) else {
            return false;
        };
        if !ctx.write_roots.iter().any(|r| next.starts_with(r)) {
            return false;
        }
        if allow_cd_advance {
            *cwd = next;
        }
        return true;
    }
    if NET_TOOLS.contains(&prog) || prog == "printenv" || prog == "env" {
        return false;
    }
    if prog == "ps" && ps_exposes_env(args) {
        return false;
    }
    if prog == "eval" {
        return cmd_safe(&args.join(" "), depth + 1, &seg_cwd, ctx)
            && here_strings
                .iter()
                .map(String::as_str)
                .chain(heredocs.iter().copied())
                .all(|body| cmd_safe(body, depth + 1, &seg_cwd, ctx));
    }
    if SHELLS.contains(&prog) {
        return check_shell_invocation(args, &here_strings, heredocs, depth, &seg_cwd, ctx);
    }
    if INTERPRETERS.contains(&prog) {
        return check_interpreter(prog, args, &here_strings, heredocs, &seg_cwd, ctx);
    }
    if prog == "dd" {
        return args
            .iter()
            .filter_map(|a| a.strip_prefix("of="))
            .all(|p| inside_roots(p, &seg_cwd, &ctx.write_roots, ctx));
    }
    if prog == "mktemp" {
        return check_mutating_operands("mktemp", args, &seg_cwd, ctx);
    }
    if prog == "sed" {
        return check_sed_inplace(args, &seg_cwd, ctx);
    }
    if prog == "tar" {
        return check_tar(args, &seg_cwd, ctx);
    }
    if MUTATING_PROGS.contains(&prog) {
        return check_mutating_operands(prog, args, &seg_cwd, ctx);
    }
    if READ_PROGS.contains(&prog) {
        return check_explicit_read_paths(args, &seg_cwd, ctx);
    }
    true
}

fn cmd_safe(cmd: &str, depth: usize, initial_cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    if depth > MAX_DEPTH || cmd.contains('\0') {
        return false;
    }
    if cmd.trim().is_empty() {
        return true;
    }
    let Ok(preprocessed) = preprocess_redirs(cmd) else {
        return false;
    };
    let Ok(parsed) = split_shell_segments_checked(&preprocessed) else {
        return false;
    };
    for nest in &parsed.nested {
        if !cmd_safe(nest, depth + 1, initial_cwd, ctx) {
            return false;
        }
    }
    let mut cur_cwd = initial_cwd.to_path_buf();
    for (idx, seg) in parsed.segments.iter().enumerate() {
        let seg_heredocs: Vec<&str> = parsed
            .heredocs
            .iter()
            .filter(|h| h.seg_idx == idx)
            .map(|h| h.body.as_str())
            .collect();
        let allow_cd_advance = !parsed.has_group && parsed.seps.get(idx) == Some(&SegSep::And);
        if !check_segment(
            seg,
            &seg_heredocs,
            depth,
            &mut cur_cwd,
            allow_cd_advance,
            ctx,
        ) {
            return false;
        }
    }
    true
}
