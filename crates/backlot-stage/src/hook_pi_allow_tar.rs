//! Proof for `tar` modes: archive direction, list mode, and directory flags.

use std::path::{Component, Path, PathBuf};

use super::AllowCtx;
use super::paths::{inside_roots, resolve_under};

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

/// Allowed single-character short flags that consume no operand.
fn safe_short_bool(c: char) -> bool {
    matches!(
        c,
        'c' | 'r' | 'u' | 'A' | 'x' | 't' | 'z' | 'j' | 'J' | 'a' | 'v' | 'p' | 'k' | 'm' | 'o'
    )
}

/// Allowed old-style mode-word flags (first argument without leading `-`).
/// Only `'f'` may consume a value here (at most once) so positional order
/// cannot be shifted by extra value-taking letters.
fn safe_old_style_word(word: &str) -> bool {
    !word.is_empty()
        && word.matches('f').count() <= 1
        && word.chars().all(|c| c == 'f' || safe_short_bool(c))
}

/// Allowed exact boolean long options (no `=value`, no GNU abbreviations).
fn safe_long_bool(flag: &str) -> bool {
    matches!(
        flag,
        "--list"
            | "--gzip"
            | "--gunzip"
            | "--ungzip"
            | "--bzip2"
            | "--xz"
            | "--zstd"
            | "--auto-compress"
            | "--verbose"
            | "--preserve-permissions"
            | "--same-permissions"
            | "--keep-old-files"
            | "--overwrite"
            | "--no-same-owner"
            | "--no-same-permissions"
            | "--one-file-system"
            | "--numeric-owner"
            | "--ignore-failed-read"
    )
}

pub(super) fn check_tar(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    if crate::permit_rules::exec_action("tar", args) {
        return false;
    }
    let mut creates_archive = false;
    let mut extracts = false;
    let mut archives: Vec<&str> = Vec::new();
    let mut target_dir: PathBuf = cwd.to_path_buf();
    let mut transitions: Vec<PathBuf> = Vec::new();
    let mut input_files: Vec<&str> = Vec::new();
    let mut members: Vec<(&str, PathBuf)> = Vec::new();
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
            if !safe_old_style_word(s) {
                return false;
            }
            let (creates, extract) = tar_short_modes(s);
            creates_archive |= creates;
            extracts |= extract;
            if s.contains('f') {
                let Some(value) = args.get(i + 1).map(String::as_str) else {
                    return false;
                };
                archives.push(value);
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if !after_dd && s.starts_with("--") {
            let (flag, attached) = s.split_once('=').map_or((s, None), |(f, v)| (f, Some(v)));
            match flag {
                "--create" | "--append" | "--update" | "--delete" => {
                    if attached.is_some() {
                        return false;
                    }
                    creates_archive = true;
                }
                "--extract" | "--get" => {
                    if attached.is_some() {
                        return false;
                    }
                    extracts = true;
                }
                "--file" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    archives.push(value);
                    continue;
                }
                "--directory" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    let Some(next) = resolve_under(value, &target_dir, ctx) else {
                        return false;
                    };
                    target_dir = next.clone();
                    transitions.push(next);
                    continue;
                }
                "--files-from" | "--exclude-from" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    input_files.push(value);
                    continue;
                }
                "--strip-components" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                        return false;
                    }
                    continue;
                }
                "--exclude" => {
                    let Some(value) = option_value(attached, args, &mut i) else {
                        return false;
                    };
                    if value.is_empty() {
                        return false;
                    }
                    continue;
                }
                _ if safe_long_bool(flag) && attached.is_none() => {}
                // Reject unknown long options and GNU abbreviations (`--dire=`,
                // `--abso`, `--checkpoint-act=exec`, `--to-comm=`, `--index-file=`,
                // `--listed-incremental=`, `--add-file=`, etc.).
                _ => return false,
            }
            i += 1;
            continue;
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            let cluster = &s[1..];
            if cluster.is_empty() {
                return false;
            }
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
                        let Some(next) = resolve_under(value, &target_dir, ctx) else {
                            return false;
                        };
                        target_dir = next.clone();
                        transitions.push(next);
                        i += step;
                        consumed = true;
                        break;
                    }
                    'f' => {
                        let Some((value, step)) = short_value(rest, args, i) else {
                            return false;
                        };
                        archives.push(value);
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
                    c if safe_short_bool(c) => {}
                    _ => return false,
                }
            }
            if consumed {
                continue;
            }
            i += 1;
            continue;
        }
        members.push((s, target_dir.clone()));
        i += 1;
    }
    let archive_roots = if creates_archive {
        &ctx.write_roots
    } else {
        &ctx.read_roots
    };
    if !archives
        .iter()
        .all(|archive| inside_roots(archive, cwd, archive_roots, ctx))
    {
        return false;
    }
    let dir_roots = if extracts {
        &ctx.write_roots
    } else {
        &ctx.read_roots
    };
    // Every -C transition must stay in the roots for the effective mode,
    // and member paths are resolved in the directory in effect where they
    // appear. Checking only the last -C lets an earlier one write or read
    // outside while a harmless final -C satisfies the proof.
    if !transitions
        .iter()
        .all(|dir| dir_roots.iter().any(|root| dir.starts_with(root)))
    {
        return false;
    }
    if !dir_roots.iter().any(|root| target_dir.starts_with(root)) {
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
            .all(|(m, dir)| inside_roots(m, dir, &ctx.read_roots, ctx))
        {
            return false;
        }
    } else if extracts
        && members.iter().any(|(m, dir)| {
            !dir_roots.iter().any(|root| dir.starts_with(root))
                || m.starts_with('/')
                || Path::new(m)
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
        })
    {
        return false;
    }
    true
}
