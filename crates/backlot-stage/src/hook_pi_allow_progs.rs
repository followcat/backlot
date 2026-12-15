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
    "Deno.env",
    "Bun.env",
    "ENV[",
    "ENV.",
    "%ENV",
    "$ENV",
    "$_ENV",
    "$_SERVER",
    "getenv",
    "phpinfo",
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
            if let Some((_, value)) = cluster.split_once('=')
                && explicit(value)
                && !inside_roots(value, cwd, roots, ctx)
            {
                return false;
            }
            // Attached path-like values on any short flag (`git commit -q -F/etc/hostname`,
            // `make -f/outside/Makefile`, `pytest -c/outside/pytest.ini`, `make -C<dir>`).
            for (off, _) in cluster.char_indices().skip(1) {
                if !cluster[..off].bytes().all(|b| b.is_ascii_alphanumeric()) {
                    break;
                }
                let value = &cluster[off..];
                if explicit(value) && !inside_roots(value, cwd, roots, ctx) {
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

/// Scan past optional `+toolchain` and global flags to find the `cargo`
/// subcommand. Returns `Err(())` on `--config` overrides.
fn cargo_subcommand(args: &[String]) -> Result<Option<&str>, ()> {
    let mut i = usize::from(args.first().is_some_and(|a| a.starts_with('+')));
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            return Ok(None);
        }
        if a == "--config" || a.starts_with("--config=") {
            return Err(());
        }
        if !a.starts_with('-') {
            return Ok(Some(a));
        }
        if matches!(
            a,
            "-C" | "--color" | "-Z" | "--explain" | "--manifest-path" | "--target-dir"
        ) {
            i += 2;
            continue;
        }
        if !a.starts_with("--") && a.len() > 1 {
            let cluster = &a[1..];
            if let Some(pos) = cluster.find(['C', 'Z'])
                && pos + 1 == cluster.len()
            {
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    Ok(None)
}

/// Scan past global flags to find the `uv` subcommand. Returns `Err(())` on
/// config/index override flags.
fn uv_subcommand(args: &[String]) -> Result<Option<&str>, ()> {
    let mut i = 0usize;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            return Ok(None);
        }
        let flag = a.split_once('=').map_or(a, |(f, _)| f);
        if matches!(
            flag,
            "--config-file" | "--index" | "--index-url" | "--default-index" | "--extra-index-url"
        ) {
            return Err(());
        }
        if !a.starts_with('-') {
            return Ok(Some(a));
        }
        if matches!(
            a,
            "--directory" | "--project" | "--cache-dir" | "--python" | "-p" | "-C"
        ) {
            i += 2;
            continue;
        }
        i += 1;
    }
    Ok(None)
}

fn check_runner(prog: &str, args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    if prog == "uv" {
        match uv_subcommand(args) {
            Ok(Some("tool" | "run" | "publish")) | Err(()) => return false,
            Ok(_) => {}
        }
    }
    if prog == "cargo" {
        match cargo_subcommand(args) {
            Ok(Some("install" | "publish" | "yank" | "owner" | "login")) | Err(()) => {
                return false;
            }
            Ok(_) => {}
        }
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
        if let Some((flag, value)) = arg.split_once('=') {
            if matches!(flag, "--directory" | "--project") {
                let next = resolve_under(value, cwd, ctx)?;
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
                flag,
                "--extra" | "--group" | "--only-group" | "--no-group" | "--package" | "--python"
            ) {
                if value.is_empty() {
                    return None;
                }
                if flag == "--python"
                    && (value.starts_with(['/', '~'])
                        || Path::new(value)
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir)))
                    && !inside_roots(value, cwd, &ctx.read_roots, ctx)
                {
                    return None;
                }
                i += 1;
                continue;
            }
            if flag == "--with" {
                if !matches!(ctx.tier, RoleTier::Actor | RoleTier::Director)
                    || !ctx.declared_uv_with.contains(value)
                {
                    return None;
                }
                i += 1;
                continue;
            }
            // Reject undeclared `--with=`, `--with-editable=`, `--index-url=`,
            // `--default-index=`, `--extra-index-url=`, `--env-file=`,
            // `--config-file=`, and any unknown `--flag=val`.
            return None;
        }
        if arg == "--with" {
            let value = tokens.get(i + 1)?;
            if !matches!(ctx.tier, RoleTier::Actor | RoleTier::Director)
                || !ctx.declared_uv_with.contains(value)
            {
                return None;
            }
            i += 2;
            continue;
        }
        if matches!(
            arg,
            "--extra" | "--group" | "--only-group" | "--no-group" | "--package" | "--python" | "-p"
        ) {
            let value = tokens.get(i + 1)?;
            if value.is_empty() || value.starts_with('-') {
                return None;
            }
            if matches!(arg, "--python" | "-p")
                && (value.starts_with(['/', '~'])
                    || Path::new(value)
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir)))
                && !inside_roots(value, cwd, &ctx.read_roots, ctx)
            {
                return None;
            }
            i += 2;
            continue;
        }
        if matches!(
            arg,
            "--frozen"
                | "--locked"
                | "--offline"
                | "--no-sync"
                | "--no-project"
                | "--isolated"
                | "--quiet"
                | "-q"
                | "--verbose"
                | "-v"
                | "--all-extras"
                | "--no-default-groups"
                | "--all-groups"
                | "--no-dev"
                | "--only-dev"
                | "--no-editable"
                | "--exact"
                | "--active"
                | "--no-active"
        ) {
            i += 1;
            continue;
        }
        // Reject `--with`, `--with-editable`, `--index-url`, `--default-index`,
        // `--extra-index-url`, `--env-file`, `--config-file`, and unknown flags.
        return None;
    }
    let rest = &tokens[i..];
    (!rest.is_empty()).then_some(rest)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check_known_program(
    prog: &str,
    args: &[String],
    io: &SegmentIo<'_>,
    depth: usize,
    cwd: &Path,
    compound: bool,
    has_tmpdir_assign: bool,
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
        let eval_args = match args.first().map(String::as_str) {
            Some("--") => &args[1..],
            Some(first) if first.starts_with('-') => return false,
            _ => args,
        };
        return ctx.tier == RoleTier::Actor
            && super::cmd_safe(&eval_args.join(" "), depth + 1, cwd, compound, ctx)
            && io.heredocs_are_quoted()
            && io
                .code_bodies()
                .all(|body| super::cmd_safe(body, depth + 1, cwd, compound, ctx));
    }
    if SHELLS.contains(&prog) {
        return super::input::check_shell_invocation(prog, args, io, depth, cwd, compound, ctx);
    }
    if INTERPRETERS.contains(&prog) {
        return super::input::check_interpreter(prog, args, io, cwd, ctx);
    }
    if prog == "dd" {
        return check_dd(args, cwd, ctx);
    }
    if prog == "mktemp" {
        return mutate::check_mutating_operands(
            "mktemp",
            args,
            cwd,
            ctx,
            compound,
            has_tmpdir_assign,
        );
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
        return mutate::check_mutating_operands(prog, args, cwd, ctx, compound, has_tmpdir_assign);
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
