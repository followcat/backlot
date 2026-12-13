//! Proof for mutating programs and archive unpack/repack operands.

use std::path::Path;

use super::AllowCtx;
use super::paths::inside_roots;

pub(super) fn check_mutating_operands(
    prog: &str,
    args: &[String],
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    let mut skip_next = false;
    let mut check_next_write = false;
    let mut check_next_read = false;
    let mut after_dd = false;
    let mut patch_dir = false;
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
        if check_next_read {
            check_next_read = false;
            if !inside_roots(s, cwd, &ctx.read_roots, ctx) {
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
                || (prog == "patch" && matches!(s, "-d" | "--directory" | "-r" | "--reject-file"))
            {
                if prog == "patch" && matches!(s, "-d" | "--directory") {
                    patch_dir = true;
                }
                check_next_write = true;
                continue;
            }
            if prog == "patch" && matches!(s, "-i" | "--input") {
                check_next_read = true;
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
            if prog == "patch" && s.starts_with("--directory=") {
                patch_dir = true;
            }
            if prog == "patch"
                && let Some(val) = s.strip_prefix("--input=")
                && !inside_roots(val, cwd, &ctx.read_roots, ctx)
            {
                return false;
            }
            if (matches!(prog, "mkdir" | "install") && matches!(s, "-m" | "--mode"))
                || (prog == "install" && matches!(s, "-o" | "-g" | "--owner" | "--group"))
                || (prog == "truncate" && matches!(s, "-s" | "--size"))
                || (prog == "shred" && matches!(s, "-n" | "--iterations" | "-s" | "--size"))
                || (prog == "patch" && matches!(s, "-p" | "--strip"))
                || (matches!(prog, "cp" | "mv" | "ln") && matches!(s, "-S" | "--suffix"))
                || (prog == "touch" && matches!(s, "-d" | "--date" | "-t" | "-r" | "--reference"))
            {
                skip_next = true;
            }
            continue;
        }
        positionals.push(s);
    }
    if check_next_read {
        return false;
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
    let lists = args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-l" | "--list" | "-p" | "--pipe" | "-t" | "--test"
        )
    });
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
