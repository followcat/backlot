//! Proof for mutating programs and archive unpack/repack operands.

use std::path::{Path, PathBuf};

use super::AllowCtx;
use super::paths::{inside_roots, resolve_under};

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
        "truncate" => match c {
            's' => Some(Skip),
            'r' => Some(Read),
            _ => None,
        },
        "shred" => matches!(c, 'n' | 's').then_some(Skip),
        "touch" => match c {
            'd' | 't' => Some(Skip),
            'r' => Some(Read),
            _ => None,
        },
        "mkdir" => (c == 'm').then_some(Skip),
        "mktemp" => (c == 'p').then_some(Write),
        _ => None,
    }
}

fn long_value_kind(prog: &str, flag: &str) -> Option<ValKind> {
    use ValKind::{Read, Skip, Write};
    match flag {
        "--target-directory" if matches!(prog, "cp" | "mv" | "ln" | "install") => Some(Write),
        "--output" if prog == "patch" => Some(Write),
        "--directory" if matches!(prog, "unzip" | "patch") => Some(Write),
        "--reject-file" if prog == "patch" => Some(Write),
        "--input" if prog == "patch" => Some(Read),
        "--mode" if matches!(prog, "mkdir" | "install") => Some(Skip),
        "--owner" | "--group" if prog == "install" => Some(Skip),
        "--date" | "--time" if prog == "touch" => Some(Skip),
        "--reference" if matches!(prog, "touch" | "chmod" | "chown" | "chgrp" | "truncate") => {
            Some(Read)
        }
        "--size" if matches!(prog, "truncate" | "shred") => Some(Skip),
        "--iterations" if prog == "shred" => Some(Skip),
        "--strip" | "--prefix" | "--fuzz" if prog == "patch" => Some(Skip),
        "--suffix" if matches!(prog, "mktemp" | "cp" | "mv" | "install" | "patch") => Some(Skip),
        _ => None,
    }
}

/// Exact boolean long options that GNU coreutils accepts with an optional
/// `=mode` value (never naming a filesystem path).
fn long_optional_nonpath_value(prog: &str, flag: &str) -> bool {
    matches!(
        (prog, flag),
        ("cp", "--preserve") | ("rm", "--interactive") | ("shred", "--remove")
    )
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
        "cp" => matches!(c, 'f' | 'i' | 'n' | 'p' | 'u' | 'v' | 'L' | 't'),
        "mv" => matches!(c, 'f' | 'i' | 'n' | 'u' | 'v' | 't'),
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
            "--force"
                | "--interactive"
                | "--no-clobber"
                | "--preserve"
                | "--verbose"
                | "--update"
                | "--dereference"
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

/// Strict option allowlists for `Actor` mutators (no unknown flags and no GNU
/// long-option abbreviations like `--target=`, `--out=`, or `--tmp=`).
fn actor_short_flag(prog: &str, c: char) -> bool {
    match prog {
        "mkdir" | "touch" | "rm" | "mktemp" => fixed_short_flag(prog, c),
        "rmdir" => matches!(c, 'p' | 'v'),
        "cp" => matches!(
            c,
            'a' | 'd'
                | 'f'
                | 'i'
                | 'n'
                | 'p'
                | 'P'
                | 'L'
                | 'H'
                | 'r'
                | 'R'
                | 'u'
                | 'v'
                | 'x'
                | 't'
                | 'T'
                | 'S'
        ),
        "mv" => matches!(c, 'f' | 'i' | 'n' | 'u' | 'v' | 't' | 'T' | 'S'),
        "ln" => matches!(c, 's' | 'f' | 'i' | 'n' | 'v' | 'T' | 't'),
        "chmod" => matches!(c, 'c' | 'f' | 'v' | 'R'),
        "chown" | "chgrp" => matches!(c, 'c' | 'f' | 'v' | 'R' | 'h' | 'H' | 'L' | 'P'),
        "install" => matches!(
            c,
            'd' | 'D' | 'p' | 'v' | 'C' | 'm' | 'o' | 'g' | 't' | 'T' | 'S'
        ),
        "truncate" => matches!(c, 'c' | 'o' | 's' | 'r'),
        "shred" => matches!(c, 'f' | 'n' | 's' | 'u' | 'v' | 'x' | 'z'),
        "tee" => matches!(c, 'a' | 'i' | 'p'),
        "patch" => matches!(
            c,
            'p' | 'i'
                | 'o'
                | 'r'
                | 'd'
                | 'R'
                | 'N'
                | 'f'
                | 't'
                | 's'
                | 'u'
                | 'c'
                | 'e'
                | 'n'
                | 'l'
                | 'E'
                | 'b'
                | 'B'
                | 'F'
                | 'g'
                | 'D'
                | 'z'
        ),
        _ => false,
    }
}

fn actor_long_flag(prog: &str, flag: &str) -> bool {
    match prog {
        "mkdir" | "touch" | "rm" | "mktemp" => fixed_long_flag(prog, flag),
        "rmdir" => matches!(
            flag,
            "--parents" | "--ignore-fail-on-non-empty" | "--verbose"
        ),
        "cp" => {
            fixed_long_flag(prog, flag)
                || matches!(
                    flag,
                    "--archive"
                        | "--no-dereference"
                        | "--recursive"
                        | "--one-file-system"
                        | "--suffix"
                        | "--parents"
                        | "--remove-destination"
                )
        }
        "mv" => fixed_long_flag(prog, flag) || flag == "--suffix",
        "ln" => matches!(
            flag,
            "--symbolic"
                | "--force"
                | "--interactive"
                | "--no-dereference"
                | "--verbose"
                | "--no-target-directory"
                | "--target-directory"
        ),
        "chmod" => matches!(
            flag,
            "--changes"
                | "--silent"
                | "--quiet"
                | "--verbose"
                | "--recursive"
                | "--no-preserve-root"
                | "--preserve-root"
                | "--reference"
        ),
        "chown" | "chgrp" => matches!(
            flag,
            "--changes"
                | "--silent"
                | "--quiet"
                | "--verbose"
                | "--recursive"
                | "--no-dereference"
                | "--dereference"
                | "--no-preserve-root"
                | "--preserve-root"
                | "--reference"
        ),
        "install" => matches!(
            flag,
            "--directory"
                | "--compare"
                | "--preserve-timestamps"
                | "--verbose"
                | "--mode"
                | "--owner"
                | "--group"
                | "--target-directory"
                | "--no-target-directory"
                | "--suffix"
        ),
        "truncate" => matches!(
            flag,
            "--no-create" | "--io-blocks" | "--size" | "--reference"
        ),
        "shred" => matches!(
            flag,
            "--force" | "--iterations" | "--size" | "--remove" | "--verbose" | "--exact" | "--zero"
        ),
        "tee" => matches!(flag, "--append" | "--ignore-interrupts"),
        "patch" => matches!(
            flag,
            "--strip"
                | "--input"
                | "--output"
                | "--reject-file"
                | "--directory"
                | "--reverse"
                | "--forward"
                | "--force"
                | "--batch"
                | "--silent"
                | "--quiet"
                | "--unified"
                | "--context"
                | "--ed"
                | "--normal"
                | "--ignore-whitespace"
                | "--remove-empty-files"
                | "--dry-run"
                | "--backup"
                | "--prefix"
                | "--suffix"
                | "--fuzz"
                | "--verbose"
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

fn check_ln_operands(
    paths: &[&str],
    symbolic: bool,
    no_target_dir: bool,
    target_dir: Option<&Path>,
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    if paths.is_empty() {
        return false;
    }
    if let Some(dir_canon) = target_dir {
        if no_target_dir {
            return false;
        }
        let base = if symbolic { dir_canon } else { cwd };
        return paths
            .iter()
            .all(|target| inside_roots(target, base, &ctx.write_roots, ctx));
    }
    match paths {
        [target] => {
            ctx.write_roots.iter().any(|r| cwd.starts_with(r))
                && inside_roots(target, cwd, &ctx.write_roots, ctx)
        }
        [target, link] => {
            let Some(link_canon) = resolve_under(link, cwd, ctx) else {
                return false;
            };
            if !ctx.write_roots.iter().any(|r| link_canon.starts_with(r)) {
                return false;
            }
            let base: &Path = if symbolic {
                if !no_target_dir && (link.ends_with('/') || link_canon.is_dir()) {
                    link_canon.as_path()
                } else {
                    let Some(parent) = link_canon.parent() else {
                        return false;
                    };
                    parent
                }
            } else {
                cwd
            };
            inside_roots(target, base, &ctx.write_roots, ctx)
        }
        _ => {
            if no_target_dir {
                return false;
            }
            let (targets, dest_slice) = paths.split_at(paths.len() - 1);
            let Some(dir_canon) = resolve_under(dest_slice[0], cwd, ctx) else {
                return false;
            };
            if !ctx.write_roots.iter().any(|r| dir_canon.starts_with(r)) {
                return false;
            }
            let base = if symbolic { dir_canon.as_path() } else { cwd };
            targets
                .iter()
                .all(|target| inside_roots(target, base, &ctx.write_roots, ctx))
        }
    }
}

pub(super) fn check_mutating_operands(
    prog: &str,
    args: &[String],
    cwd: &Path,
    ctx: &AllowCtx<'_>,
    compound: bool,
    has_tmpdir_assign: bool,
) -> bool {
    if prog == "ln" && compound {
        // Symlink/hardlink creation chained with subsequent commands can create
        // TOCTOU escapes within the same shell invocation.
        return false;
    }
    let fixed = fixed_tier_strict(prog, ctx);
    let mut after_dd = false;
    let mut patch_dir = false;
    let mut ln_symbolic = false;
    let mut ln_no_target_dir = false;
    let mut target_dir: Option<PathBuf> = None;
    let mut has_reference = false;
    let mut mktemp_dir: Option<PathBuf> = None;
    let mut mktemp_uses_tmpdir = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let s = args[i].as_str();
        if !after_dd && s == "--" {
            after_dd = true;
        } else if !after_dd && s.starts_with("--") {
            let (flag, attached) = s.split_once('=').map_or((s, None), |(f, v)| (f, Some(v)));
            let flag_ok = if fixed {
                fixed_long_flag(prog, flag)
            } else {
                actor_long_flag(prog, flag)
            };
            if !flag_ok {
                return false;
            }
            if prog == "mktemp" && flag == "--tmpdir" {
                match attached {
                    Some(dir) if !dir.is_empty() => {
                        let Some(canon) = resolve_under(dir, cwd, ctx) else {
                            return false;
                        };
                        if !ctx.write_roots.iter().any(|r| canon.starts_with(r)) {
                            return false;
                        }
                        mktemp_dir = Some(canon);
                    }
                    _ => {
                        mktemp_uses_tmpdir = true;
                    }
                }
                i += 1;
                continue;
            }
            if prog == "ln" && flag == "--symbolic" {
                ln_symbolic = true;
            }
            if prog == "ln" && flag == "--no-target-directory" {
                ln_no_target_dir = true;
            }
            if flag == "--reference" {
                has_reference = true;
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
                if flag == "--target-directory" {
                    let Some(canon) = resolve_under(value, cwd, ctx) else {
                        return false;
                    };
                    target_dir = Some(canon);
                }
                i += step;
                continue;
            }
            if attached.is_some() && !long_optional_nonpath_value(prog, flag) {
                return false;
            }
        } else if !after_dd && s.starts_with('-') && s != "-" {
            if dash_operand(prog, s) {
                positionals.push(s);
                i += 1;
                continue;
            }
            let cluster = &s[1..];
            for c in cluster.chars() {
                let flag_ok = if fixed {
                    fixed_short_flag(prog, c)
                } else {
                    actor_short_flag(prog, c)
                };
                if !flag_ok {
                    return false;
                }
                if prog == "ln" && c == 's' {
                    ln_symbolic = true;
                }
                if prog == "ln" && c == 'T' {
                    ln_no_target_dir = true;
                }
                if prog == "mktemp" && c == 't' {
                    mktemp_uses_tmpdir = true;
                }
                if short_value_kind(prog, c).is_some() {
                    // The rest of the token is this option's value.
                    break;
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
                if c == 't' && matches!(prog, "cp" | "mv" | "ln" | "install") {
                    let Some(canon) = resolve_under(value, cwd, ctx) else {
                        return false;
                    };
                    target_dir = Some(canon);
                }
                if prog == "mktemp" && c == 'p' {
                    let Some(canon) = resolve_under(value, cwd, ctx) else {
                        return false;
                    };
                    mktemp_dir = Some(canon);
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
    if prog == "mktemp" {
        if let Some(dir) = mktemp_dir {
            return positionals
                .iter()
                .all(|p| inside_roots(p, &dir, &ctx.write_roots, ctx));
        }
        if positionals.is_empty() || mktemp_uses_tmpdir {
            if !ctx.role_vars_stable || has_tmpdir_assign {
                return false;
            }
            let Some(rd) = ctx.role_dir else {
                return false;
            };
            let tmp_dir = crate::permit_cmd::deepest_canonical(&rd.join("tmp"));
            return ctx.write_roots.iter().any(|r| tmp_dir.starts_with(r))
                && positionals
                    .iter()
                    .all(|p| inside_roots(p, &tmp_dir, &ctx.write_roots, ctx));
        }
        return positionals
            .iter()
            .all(|p| inside_roots(p, cwd, &ctx.write_roots, ctx));
    }
    if prog == "patch"
        && !patch_dir
        && ctx.tier != super::RoleTier::Actor
        && !ctx.write_roots.iter().any(|root| cwd.starts_with(root))
    {
        // patch without -d changes files in its cwd; a read-root cwd asks.
        return false;
    }
    let skip_first = usize::from(matches!(prog, "chmod" | "chown" | "chgrp") && !has_reference);
    let paths = positionals.get(skip_first..).unwrap_or_default();
    if prog == "ln" {
        return check_ln_operands(
            paths,
            ln_symbolic,
            ln_no_target_dir,
            target_dir.as_deref(),
            cwd,
            ctx,
        );
    }
    if prog == "cp" {
        if target_dir.is_some() {
            return !paths.is_empty()
                && paths
                    .iter()
                    .all(|p| inside_roots(p, cwd, &ctx.read_roots, ctx));
        }
        if paths.len() >= 2 {
            let (sources, dests) = paths.split_at(paths.len() - 1);
            return sources
                .iter()
                .all(|p| inside_roots(p, cwd, &ctx.read_roots, ctx))
                && dests
                    .iter()
                    .all(|p| inside_roots(p, cwd, &ctx.write_roots, ctx));
        }
    }
    paths
        .iter()
        .all(|p| inside_roots(p, cwd, &ctx.write_roots, ctx))
}

/// Archive reads (`unzip`) and archive writes (`zip`) name different
/// directions, so they are checked separately from the generic writers.
pub(super) fn check_unzip(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut has_dir = false;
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
        if !after_dd && s.starts_with("--") {
            let (flag, attached) = s.split_once('=').map_or((s, None), |(f, v)| (f, Some(v)));
            match flag {
                "--directory" => {
                    let (value, step) = match attached {
                        Some(v) => (v, 1usize),
                        None => match args.get(i + 1) {
                            Some(v) => (v.as_str(), 2usize),
                            None => return false,
                        },
                    };
                    if !inside_roots(value, cwd, &ctx.write_roots, ctx) {
                        return false;
                    }
                    has_dir = true;
                    i += step;
                    continue;
                }
                "--list" | "--pipe" | "--test" if attached.is_none() => {
                    if positionals.is_empty() {
                        lists = true;
                    }
                    i += 1;
                    continue;
                }
                _ => return false,
            }
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            let cluster = &s[1..];
            let mut step = 1usize;
            for (off, c) in cluster.char_indices() {
                match c {
                    'd' => {
                        let rest = &cluster[off + c.len_utf8()..];
                        let (value, consumed) = if rest.is_empty() {
                            match args.get(i + 1) {
                                Some(v) => (v.as_str(), 2usize),
                                None => return false,
                            }
                        } else {
                            (rest, 1usize)
                        };
                        if !inside_roots(value, cwd, &ctx.write_roots, ctx) {
                            return false;
                        }
                        has_dir = true;
                        step = consumed;
                        break;
                    }
                    'l' | 'p' | 't' | 'c' | 'v' => {
                        // Only options before the archive select list/test mode;
                        // a later `-l`-looking token is a member pattern.
                        if positionals.is_empty() {
                            lists = true;
                        }
                    }
                    'q' | 'o' | 'n' | 'u' | 'f' | 'j' => {}
                    _ => return false,
                }
            }
            i += step;
            continue;
        }
        positionals.push(s);
        i += 1;
    }
    if !has_dir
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
        if !after_dd && s.starts_with("--") {
            // Strict allowlist of safe boolean long options; blocks
            // `--output-file`, `--temp-path`, `--logfile-path`,
            // `--unzip-command`, `--test`, and unknown/abbreviated flags.
            if !matches!(
                s,
                "--recurse-paths"
                    | "--quiet"
                    | "--verbose"
                    | "--junk-paths"
                    | "--update"
                    | "--freshen"
                    | "--symlinks"
                    | "--no-extra"
                    | "--no-dir-entries"
                    | "--store"
                    | "--fast"
                    | "--best"
            ) {
                return false;
            }
            continue;
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            // Strict allowlist of safe short boolean/level flags; blocks
            // `-O`, `-b`, `-l`/`-lf`, `-T`/`-TT`, `-@`, and unknown flags.
            let cluster = &s[1..];
            if cluster.is_empty()
                || !cluster.chars().all(|c| {
                    matches!(
                        c,
                        'r' | 'q' | 'v' | 'j' | 'u' | 'f' | 'y' | 'X' | 'D' | '0'..='9'
                    )
                })
            {
                return false;
            }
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
