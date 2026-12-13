//! Proof for `tar` modes: archive direction, list mode, and directory flags.

use std::path::{Component, Path, PathBuf};

use super::AllowCtx;
use super::paths::inside_roots;

/// Read one optional value for a long option (`=value`) or the next token.
fn option_value<'a>(
    attached: Option<&'a str>,
    args: &'a [String],
    i: &mut usize,
) -> Option<&'a str> {
    if let Some(value) = attached {
        *i += 1;
        return Some(value);
    }
    let value = args.get(*i + 1).map(String::as_str);
    if value.is_some() {
        *i += 2;
    }
    value
}

fn short_value<'a>(rest: &'a str, args: &'a [String], i: usize) -> Option<(&'a str, usize)> {
    if !rest.is_empty() {
        return Some((rest, 1));
    }
    Some((args.get(i + 1).map(String::as_str)?, 2))
}

fn tar_short_modes(cluster: &str) -> (bool, bool) {
    let mut creates = false;
    let mut extracts = false;
    for c in cluster.chars() {
        match c {
            'c' | 'r' | 'u' | 'A' => creates = true,
            'x' => extracts = true,
            _ => {}
        }
    }
    (creates, extracts)
}

pub(super) fn check_tar(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    if crate::permit_rules::exec_action("tar", args) {
        return false;
    }
    let mut creates_archive = false;
    let mut extracts = false;
    let mut archive: Option<&str> = None;
    let mut target_dir: PathBuf = cwd.to_path_buf();
    let mut input_files: Vec<&str> = Vec::new();
    let mut members: Vec<&str> = Vec::new();
    let mut after_dd = false;
    let mut i = 0usize;
    while i < args.len() {
        let s = args[i].as_str();
        if !after_dd && s == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !after_dd && i == 0 && !s.starts_with('-') {
            // Old-style mode word, e.g. `tar czf out.tar src`.
            let (creates, extract) = tar_short_modes(s);
            creates_archive |= creates;
            extracts |= extract;
            if s.contains('f') {
                let Some(value) = args.get(i + 1).map(String::as_str) else {
                    return false;
                };
                archive = Some(value);
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if !after_dd && s.starts_with("--") {
            let (flag, attached) = s.split_once('=').map_or((s, None), |(f, v)| (f, Some(v)));
            match flag {
                "--create" | "--append" | "--update" | "--delete" => creates_archive = true,
                "--extract" | "--get" => extracts = true,
                "--file" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    archive = Some(value);
                    continue;
                }
                "--directory" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    let Some(next) = super::paths::resolve_under(value, cwd, ctx) else {
                        return false;
                    };
                    target_dir = next;
                    continue;
                }
                "--files-from" | "--exclude-from" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    input_files.push(value);
                    continue;
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            let cluster = &s[1..];
            let (creates, extract) = tar_short_modes(cluster);
            creates_archive |= creates;
            extracts |= extract;
            let mut consumed = false;
            for (off, c) in cluster.char_indices() {
                let rest = &cluster[off + c.len_utf8()..];
                match c {
                    'C' => {
                        let Some((value, step)) = short_value(rest, args, i) else {
                            return false;
                        };
                        let Some(next) = super::paths::resolve_under(value, cwd, ctx) else {
                            return false;
                        };
                        target_dir = next;
                        i += step;
                        consumed = true;
                        break;
                    }
                    'f' => {
                        let Some((value, step)) = short_value(rest, args, i) else {
                            return false;
                        };
                        archive = Some(value);
                        i += step;
                        consumed = true;
                        break;
                    }
                    'T' | 'X' => {
                        let Some((value, step)) = short_value(rest, args, i) else {
                            return false;
                        };
                        input_files.push(value);
                        i += step;
                        consumed = true;
                        break;
                    }
                    _ => {}
                }
            }
            if consumed {
                continue;
            }
            i += 1;
            continue;
        }
        members.push(s);
        i += 1;
    }
    let archive_roots = if creates_archive {
        &ctx.write_roots
    } else {
        &ctx.read_roots
    };
    if let Some(archive) = archive
        && !inside_roots(archive, cwd, archive_roots, ctx)
    {
        return false;
    }
    let dir_roots = if extracts {
        &ctx.write_roots
    } else {
        &ctx.read_roots
    };
    if !dir_roots.iter().any(|r| target_dir.starts_with(r)) {
        return false;
    }
    if !input_files
        .iter()
        .all(|f| inside_roots(f, cwd, &ctx.read_roots, ctx))
    {
        return false;
    }
    if creates_archive {
        if !members
            .iter()
            .all(|m| inside_roots(m, &target_dir, &ctx.read_roots, ctx))
        {
            return false;
        }
    } else if extracts
        && members.iter().any(|m| {
            m.starts_with('/')
                || Path::new(m)
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
        })
    {
        return false;
    }
    true
}
