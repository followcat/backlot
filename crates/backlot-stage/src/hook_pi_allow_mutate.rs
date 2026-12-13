//! Proof for mutating programs and archive unpack/repack operands.

use std::path::Path;

use super::AllowCtx;
use super::paths::inside_roots;

/// How an option's value is used: not a path, read input, or write target.
#[derive(Copy, Clone, PartialEq, Eq)]
enum ValKind {
    Skip,
    Read,
    Write,
}

/// Short options that consume a value, including attached forms such as
/// `-t.` or `-p1`. Values that are not listed here stay boolean flags.
fn short_value_kind(prog: &str, c: char) -> Option<ValKind> {
    use ValKind::{Read, Skip, Write};
    match prog {
        "cp" | "mv" | "ln" => match c {
            't' => Some(Write),
            'S' => Some(Skip),
            _ => None,
        },
        "install" => match c {
            't' => Some(Write),
            'm' | 'o' | 'g' | 'S' => Some(Skip),
            _ => None,
        },
        "patch" => match c {
            'd' | 'o' | 'r' => Some(Write),
            'i' => Some(Read),
            'p' | 'B' | 'F' | 'g' | 'D' | 'z' => Some(Skip),
            _ => None,
        },
        "truncate" => (c == 's').then_some(Skip),
        "shred" => matches!(c, 'n' | 's').then_some(Skip),
        "touch" => matches!(c, 'd' | 't' | 'r').then_some(Skip),
        "mkdir" => (c == 'm').then_some(Skip),
        "mktemp" => (c == 'p').then_some(Write),
        _ => None,
    }
}

fn long_value_kind(prog: &str, flag: &str) -> Option<ValKind> {
    use ValKind::{Read, Skip, Write};
    match flag {
        "--target-directory" | "--output" | "--tmpdir" => Some(Write),
        "--directory" if matches!(prog, "unzip" | "patch") => Some(Write),
        "--reject-file" if prog == "patch" => Some(Write),
        "--input" if prog == "patch" => Some(Read),
        "--mode" if prog == "mkdir" => Some(Skip),
        "--date" | "--reference" | "--time" if prog == "touch" => Some(Skip),
        "--suffix" if prog == "mktemp" => Some(Skip),
        _ => None,
    }
}

/// `chmod`/`chown`/`chgrp` take their mode or owner as the first positional
/// and accept a leading `-`, so `chmod -w file` is a mode, not an option.
/// Anything that is not one of their boolean option letters is that operand
/// and must stay visible to the path proof.
fn dash_operand(prog: &str, token: &str) -> bool {
    if !matches!(prog, "chmod" | "chown" | "chgrp")
        || !token.starts_with('-')
        || token.starts_with("--")
    {
        return false;
    }
    !token[1..]
        .chars()
        .all(|c| matches!(c, 'c' | 'f' | 'v' | 'R' | 'h'))
}

/// Options a fixed tier may use on its flat private writers. Anything else
/// (including GNU long-option abbreviations) asks: an unlisted option can
/// name another write target that the operand proof never sees.
fn fixed_short_flag(prog: &str, c: char) -> bool {
    match prog {
        "mkdir" => matches!(c, 'p' | 'm' | 'v'),
        "touch" => matches!(c, 'a' | 'c' | 'm' | 'h' | 'd' | 't' | 'r'),
        "rm" => matches!(c, 'f' | 'i' | 'r' | 'R' | 'v' | 'd' | 'I'),
        "cp" => matches!(
            c,
            'a' | 'f' | 'i' | 'n' | 'p' | 'R' | 'r' | 'u' | 'v' | 'L' | 'P' | 'd' | 't' | 'S'
        ),
        "mv" => matches!(c, 'f' | 'i' | 'n' | 'u' | 'v' | 't' | 'S'),
        "mktemp" => matches!(c, 'd' | 'u' | 'q' | 't' | 'p'),
        _ => false,
    }
}

fn fixed_long_flag(prog: &str, flag: &str) -> bool {
    match prog {
        "mkdir" => matches!(flag, "--parents" | "--mode" | "--verbose"),
        "touch" => matches!(
            flag,
            "--no-create" | "--no-dereference" | "--date" | "--reference" | "--time"
        ),
        "rm" => matches!(
            flag,
            "--force"
                | "--interactive"
                | "--recursive"
                | "--verbose"
                | "--dir"
                | "--one-file-system"
                | "--preserve-root"
                | "--no-preserve-root"
        ),
        "cp" => matches!(
            flag,
            "--archive"
                | "--force"
                | "--interactive"
                | "--no-clobber"
                | "--preserve"
                | "--recursive"
                | "--verbose"
                | "--update"
                | "--dereference"
                | "--no-dereference"
                | "--target-directory"
                | "--no-target-directory"
                | "--strip-trailing-slashes"
        ),
        "mv" => matches!(
            flag,
            "--force"
                | "--interactive"
                | "--no-clobber"
                | "--verbose"
                | "--update"
                | "--target-directory"
                | "--no-target-directory"
                | "--strip-trailing-slashes"
        ),
        "mktemp" => matches!(
            flag,
            "--directory" | "--dry-run" | "--quiet" | "--suffix" | "--tmpdir"
        ),
        _ => false,
    }
}

fn fixed_tier_strict(prog: &str, ctx: &AllowCtx<'_>) -> bool {
    ctx.tier != super::RoleTier::Actor
        && matches!(prog, "mkdir" | "touch" | "rm" | "cp" | "mv" | "mktemp")
}

fn value_inside(kind: ValKind, value: &str, cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    match kind {
        ValKind::Skip => true,
        ValKind::Read => inside_roots(value, cwd, &ctx.read_roots, ctx),
        ValKind::Write => inside_roots(value, cwd, &ctx.write_roots, ctx),
    }
}

pub(super) fn check_mutating_operands(
    prog: &str,
    args: &[String],
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    let strict = fixed_tier_strict(prog, ctx);
    let mut after_dd = false;
    let mut patch_dir = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let s = args[i].as_str();
        if !after_dd && s == "--" {
            after_dd = true;
        } else if !after_dd && s.starts_with("--") {
            let (flag, attached) = s.split_once('=').map_or((s, None), |(f, v)| (f, Some(v)));
            if strict && !fixed_long_flag(prog, flag) {
                return false;
            }
            if let Some(kind) = long_value_kind(prog, flag) {
                let (value, step) = match attached {
                    Some(value) => (value, 1usize),
                    None => match args.get(i + 1) {
                        Some(value) => (value.as_str(), 2usize),
                        None => return false,
                    },
                };
                if prog == "patch" && flag == "--directory" {
                    patch_dir = true;
                }
                if !value_inside(kind, value, cwd, ctx) {
                    return false;
                }
                i += step;
                continue;
            }
        } else if !after_dd && s.starts_with('-') && s != "-" {
            if dash_operand(prog, s) {
                positionals.push(s);
                i += 1;
                continue;
            }
            let cluster = &s[1..];
            if strict {
                for c in cluster.chars() {
                    if !fixed_short_flag(prog, c) {
                        return false;
                    }
                    if short_value_kind(prog, c).is_some() {
                        // The rest of the token is this option's value.
                        break;
                    }
                }
            }
            let mut step = 1usize;
            for (off, c) in cluster.char_indices() {
                let Some(kind) = short_value_kind(prog, c) else {
                    continue;
                };
                let rest = &cluster[off + c.len_utf8()..];
                let (value, consumed) = if rest.is_empty() {
                    match args.get(i + 1) {
                        Some(value) => (value.as_str(), 2usize),
                        None => return false,
                    }
                } else {
                    (rest, 1usize)
                };
                if prog == "patch" && c == 'd' {
                    patch_dir = true;
                }
                if !value_inside(kind, value, cwd, ctx) {
                    return false;
                }
                step = consumed;
                break;
            }
            i += step;
            continue;
        } else {
            positionals.push(s);
        }
        i += 1;
    }
    if prog == "patch"
        && !patch_dir
        && ctx.tier != super::RoleTier::Actor
        && !ctx.write_roots.iter().any(|root| cwd.starts_with(root))
    {
        // patch without -d changes files in its cwd; a read-root cwd asks.
        return false;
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

/// Archive reads (`unzip`) and archive writes (`zip`) name different
/// directions, so they are checked separately from the generic writers.
pub(super) fn check_unzip(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut dir: Option<&str> = None;
    let mut after_dd = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut lists = false;
    let mut i = 0usize;
    while i < args.len() {
        let s = args[i].as_str();
        if !after_dd && s == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !after_dd && s.starts_with('-') {
            if s == "-d" || s == "--directory" {
                let Some(value) = args.get(i + 1) else {
                    return false;
                };
                dir = Some(value);
                i += 2;
                continue;
            }
            if let Some(value) = s.strip_prefix("-d") {
                dir = Some(value);
            }
            if let Some(value) = s.strip_prefix("--directory=") {
                dir = Some(value);
            }
            if positionals.is_empty()
                && matches!(s, "-l" | "--list" | "-p" | "--pipe" | "-t" | "--test")
            {
                // Only options before the archive are options; a later
                // `-l`-looking word is a member pattern, not list mode.
                lists = true;
            }
            i += 1;
            continue;
        }
        positionals.push(s);
        i += 1;
    }
    if let Some(dir) = dir
        && !inside_roots(dir, cwd, &ctx.write_roots, ctx)
    {
        return false;
    }
    if dir.is_none()
        && !lists
        && ctx.tier != super::RoleTier::Actor
        && !ctx.write_roots.iter().any(|root| cwd.starts_with(root))
    {
        // Without -d, unzip extracts into its cwd; only proven write roots
        // are safe. Listing/printing modes do not touch disk.
        return false;
    }
    let Some(archive) = positionals.first() else {
        return false;
    };
    inside_roots(archive, cwd, &ctx.read_roots, ctx)
}

pub(super) fn check_zip(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut after_dd = false;
    let mut positionals: Vec<&str> = Vec::new();
    for a in args {
        let s = a.as_str();
        if !after_dd && s == "--" {
            after_dd = true;
            continue;
        }
        if !after_dd && s.starts_with('-') {
            continue;
        }
        positionals.push(s);
    }
    let Some((archive, sources)) = positionals.split_first() else {
        return false;
    };
    inside_roots(archive, cwd, &ctx.write_roots, ctx)
        && sources
            .iter()
            .all(|p| inside_roots(p, cwd, &ctx.read_roots, ctx))
}
