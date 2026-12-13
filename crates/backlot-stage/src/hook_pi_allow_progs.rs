//! Program dispatch for the writable-actor auto-allow classifier: known
//! read-only proofs, trusted runners, git, and wrapper unwrapping.

use std::path::{Path, PathBuf};

use super::input::{INTERPRETERS, SHELLS};
use super::paths::{expand_words, inside_roots, resolve_under};
use super::{AllowCtx, RoleTier, SegmentIo};
use super::{mutate, sed, tar};

pub(super) const ENV_SNIPPET_MARKERS: &[&str] = &[
    "os.environ",
    "os.getenv",
    "process.env",
    "ENV[",
    "ENV.",
    "%ENV",
    "/proc/",
];

const NET_TOOLS: &[&str] = &[
    "curl", "wget", "nc", "ncat", "netcat", "socat", "fetch", "http", "https", "xh", "ssh", "scp",
    "sftp", "rsync", "ftp", "lftp", "telnet", "dig", "nslookup", "nmap", "ping",
];

pub(super) const MUTATING_PROGS: &[&str] = &[
    "rm", "rmdir", "mv", "cp", "chmod", "chown", "chgrp", "ln", "install", "truncate", "shred",
    "tee", "touch", "mkdir", "patch",
];

/// Flag-heavy mutators and archivers whose proof needs option parsing that a
/// fixed tier does not own. Fixed roles auto-allow only flat private writes
/// (`mkdir`, `touch`, `rm`, `cp`, `mv`, `mktemp`, plain `sed`); everything here
/// asks instead of relying on per-flag checks.
const FIXED_TIER_ASK_PROGS: &[&str] = &[
    "rmdir", "tee", "chmod", "chown", "chgrp", "ln", "install", "truncate", "shred", "patch",
    "tar", "zip", "unzip",
];

/// Test/build runners that execute code the actor already owns. They stay
/// auto-allowed, but path-shaped arguments must still stay inside the read
/// roots, and package-install or tool-run subcommands ask.
const RUNNERS: &[&str] = &[
    "pytest", "py.test", "cargo", "go", "make", "just", "npm", "pnpm", "yarn", "tox", "nox",
    "mypy", "ruff", "flake8", "pylint", "black", "isort", "tsc", "eslint", "jest", "vitest",
    "prettier", "uv",
];

pub(super) fn read_program(prog: &str, args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut words = vec![prog.to_string()];
    words.extend(expand_words(args, ctx));
    crate::readonly_args::check_program(&words, cwd, &ctx.read_roots, ctx.home).is_ok()
}

fn explicit_paths(args: &[String], cwd: &Path, roots: &[PathBuf], ctx: &AllowCtx<'_>) -> bool {
    let explicit = |s: &str| {
        s.starts_with(['/', '~'])
            || Path::new(s)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
    };
    for a in args {
        let s = a.as_str();
        if s == "-" {
            continue;
        }
        if s.starts_with("--") {
            if let Some((_, value)) = s.split_once('=')
                && explicit(value)
                && !inside_roots(value, cwd, roots, ctx)
            {
                return false;
            }
            continue;
        }
        if let Some(cluster) = s.strip_prefix('-') {
            // Attached values (`make -C<dir>`, `go -C<dir>`) name a
            // directory the runner changes into; check it like a positional.
            if let Some(off) = cluster.find('C') {
                let value = &cluster[off + 1..];
                if !value.is_empty() && explicit(value) && !inside_roots(value, cwd, roots, ctx) {
                    return false;
                }
            }
            continue;
        }
        if explicit(s) && !inside_roots(s, cwd, roots, ctx) {
            return false;
        }
    }
    true
}

pub(super) fn explicit_read_paths(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    explicit_paths(args, cwd, &ctx.read_roots, ctx)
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

fn check_git(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    if crate::permit_rules::exec_action("git", args) {
        return false;
    }
    match ctx.tier {
        RoleTier::Director => super::gitcheck::check_director_git(args, cwd, ctx),
        RoleTier::ProducerWriter => read_program("git", args, cwd, ctx),
        RoleTier::Actor => explicit_read_paths(args, cwd, ctx),
    }
}

/// Shell builtins a fixed read/write tier may run without a prompt. `read`
/// only takes `-r` and lowercase shell names, so it can read stdin but cannot
/// overwrite PATH/IFS/LD_PRELOAD or another environment variable.
pub(super) fn is_runner(prog: &str) -> bool {
    RUNNERS.contains(&prog)
}

pub(super) fn runner_blocked_for_tier(prog: &str, tier: RoleTier) -> bool {
    tier == RoleTier::ProducerWriter && RUNNERS.contains(&prog)
}

fn short_has(arg: &str, needle: char) -> bool {
    arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 && arg[1..].contains(needle)
}

pub(super) fn hardlink_requested(prog: &str, args: &[String]) -> bool {
    // Options end at `--`; a later `-s`/`-l`-looking token is an operand, so
    // it must not hide a hardlink request from the proof.
    let mut options = args.iter().take_while(|a| a.as_str() != "--");
    match prog {
        "ln" => !options.any(|a| a == "--symbolic" || short_has(a, 's')),
        "cp" => options.any(|a| {
            matches!(a.as_str(), "--link" | "--symbolic-link")
                || short_has(a, 'l')
                || short_has(a, 's')
        }),
        _ => false,
    }
}

fn check_runner(prog: &str, args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    if prog == "uv"
        && args
            .first()
            .is_some_and(|a| matches!(a.as_str(), "tool" | "run"))
    {
        return false;
    }
    if prog == "cargo"
        && args
            .first()
            .is_some_and(|a| matches!(a.as_str(), "install" | "publish"))
    {
        return false;
    }
    if ctx.tier == RoleTier::Actor {
        explicit_read_paths(args, cwd, ctx)
    } else {
        explicit_paths(args, cwd, &ctx.write_roots, ctx)
    }
}

fn check_dd(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    for a in args {
        let s = a.as_str();
        if let Some(path) = s.strip_prefix("of=")
            && !inside_roots(path, cwd, &ctx.write_roots, ctx)
        {
            return false;
        }
        if let Some(path) = s.strip_prefix("if=")
            && !inside_roots(path, cwd, &ctx.read_roots, ctx)
        {
            return false;
        }
        if !s.starts_with("if=") && !s.starts_with("of=") {
            return false;
        }
    }
    true
}

pub(super) fn wrapper_prefix_safe(
    prefix: &[String],
    cwd: &mut PathBuf,
    ctx: &AllowCtx<'_>,
) -> bool {
    let mut i = 0usize;
    while i < prefix.len() {
        let tok = prefix[i].as_str();
        if matches!(tok, "-C" | "--chdir") {
            let Some(dir) = prefix.get(i + 1) else {
                return false;
            };
            let Some(next) = resolve_under(dir, cwd, ctx) else {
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
            let Some(next) = resolve_under(dir, cwd, ctx) else {
                return false;
            };
            if !ctx.write_roots.iter().any(|r| next.starts_with(r)) {
                return false;
            }
            *cwd = next;
            i += 1;
            continue;
        }
        // `env -C<dir>` attaches the directory to the short flag.
        if tok.starts_with('-') && !tok.starts_with("--") {
            let cluster = &tok[1..];
            if let Some(off) = cluster.find('C') {
                let rest = &cluster[off + 1..];
                let (dir, step) = if rest.is_empty() {
                    match prefix.get(i + 1) {
                        Some(dir) => (dir.as_str(), 2usize),
                        None => return false,
                    }
                } else {
                    (rest, 1usize)
                };
                let Some(next) = resolve_under(dir, cwd, ctx) else {
                    return false;
                };
                if !ctx.write_roots.iter().any(|r| next.starts_with(r)) {
                    return false;
                }
                *cwd = next;
                i += step;
                continue;
            }
        }
        i += 1;
    }
    true
}

pub(super) fn unwrap_uv_run<'a>(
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
            let next = resolve_under(dir, cwd, ctx)?;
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
            let next = resolve_under(dir, cwd, ctx)?;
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

pub(super) fn check_known_program(
    prog: &str,
    args: &[String],
    io: &SegmentIo<'_>,
    depth: usize,
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    if NET_TOOLS.contains(&prog) || matches!(prog, "printenv" | "env") {
        return false;
    }
    if ctx.tier != RoleTier::Actor && FIXED_TIER_ASK_PROGS.contains(&prog) {
        return false;
    }
    if prog == "read" {
        return ctx.tier != RoleTier::Actor && super::readcheck::check_read_builtin(args);
    }
    if prog == "eval" {
        return ctx.tier == RoleTier::Actor
            && super::cmd_safe(&args.join(" "), depth + 1, cwd, ctx)
            && io.heredocs_are_quoted()
            && io
                .code_bodies()
                .all(|body| super::cmd_safe(body, depth + 1, cwd, ctx));
    }
    if SHELLS.contains(&prog) {
        return super::input::check_shell_invocation(args, io, depth, cwd, ctx);
    }
    if INTERPRETERS.contains(&prog) {
        return super::input::check_interpreter(prog, args, io, cwd, ctx);
    }
    if prog == "dd" {
        return check_dd(args, cwd, ctx);
    }
    if prog == "ps" {
        return !ps_exposes_env(args);
    }
    if prog == "mktemp" {
        return mutate::check_mutating_operands("mktemp", args, cwd, ctx);
    }
    if prog == "sed" {
        return sed::check_sed_inplace(args, cwd, ctx);
    }
    if prog == "tar" {
        return tar::check_tar(args, cwd, ctx);
    }
    if prog == "git" {
        return check_git(args, cwd, ctx);
    }
    if prog == "unzip" {
        return mutate::check_unzip(args, cwd, ctx);
    }
    if prog == "zip" {
        return mutate::check_zip(args, cwd, ctx);
    }
    if crate::permit_rules::exec_action(prog, args) {
        return false;
    }
    if ctx.tier != RoleTier::Actor && hardlink_requested(prog, args) {
        return false;
    }
    if MUTATING_PROGS.contains(&prog) {
        return mutate::check_mutating_operands(prog, args, cwd, ctx);
    }
    if crate::readonly_args::is_readonly_program(prog) {
        return read_program(prog, args, cwd, ctx);
    }
    if RUNNERS.contains(&prog) {
        if runner_blocked_for_tier(prog, ctx.tier) {
            return false;
        }
        if ctx.tier != RoleTier::Actor && !ctx.write_roots.iter().any(|root| cwd.starts_with(root))
        {
            return false;
        }
        return check_runner(prog, args, cwd, ctx);
    }
    false
}
