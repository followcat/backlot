//! Proof for `sed`: script write/exec/read commands, script files, and targets.

use std::path::Path;

use super::AllowCtx;
use super::paths::inside_roots;
use super::sed_script::{script_reads_outside, script_writes_or_execs};

const SAFE_SED_LONG_OPTIONS: &[&str] = &[
    "--quiet",
    "--silent",
    "--posix",
    "--regexp-extended",
    "--separate",
    "--unbuffered",
    "--follow-symlinks",
    "--zero-terminated",
    "--sandbox",
    "--debug",
    "--help",
    "--version",
];

/// GNU sed replaces `*` in an in-place backup suffix with the input file name,
/// and a `/` in the suffix writes the backup outside the file's directory, so
/// both can escape the proven write roots.
fn unsafe_backup_suffix(suffix: &str) -> bool {
    suffix.contains('/') || suffix.contains('*')
}

pub(super) fn check_sed_inplace(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let mut inplace = false;
    let mut has_script_flag = false;
    let mut skip_next = false;
    let mut after_dd = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut scripts: Vec<&str> = Vec::new();
    for a in args {
        let s = a.as_str();
        if skip_next {
            skip_next = false;
            scripts.push(s);
            continue;
        }
        if !after_dd && s == "--" {
            after_dd = true;
            continue;
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            if s == "--in-place" || s.starts_with("--in-place=") {
                if let Some(suffix) = s.strip_prefix("--in-place=")
                    && unsafe_backup_suffix(suffix)
                {
                    return false;
                }
                inplace = true;
            } else if matches!(s, "-e" | "--expression") {
                has_script_flag = true;
                skip_next = true;
            } else if let Some(script) = s.strip_prefix("--expression=") {
                has_script_flag = true;
                scripts.push(script);
            } else if s == "-f" || s == "--file" || s.starts_with("--file=") {
                // A script file can hold an unproven `w`/`W`/`e` command.
                return false;
            } else if s.starts_with("--") {
                if !SAFE_SED_LONG_OPTIONS.contains(&s.split_once('=').map_or(s, |(f, _)| f)) {
                    return false;
                }
            } else if let Some(script) = s.strip_prefix("-e") {
                has_script_flag = true;
                scripts.push(script);
            } else {
                let cluster = &s[1..];
                if cluster.contains('f') {
                    return false;
                }
                if let Some(off) = cluster.find('i') {
                    if unsafe_backup_suffix(&cluster[off + 1..]) {
                        return false;
                    }
                    inplace = true;
                }
                if cluster.contains('e') {
                    // A clustered `-e` cannot be separated from other flags.
                    return false;
                }
                if cluster
                    .chars()
                    .any(|c| !matches!(c, 'n' | 'r' | 'E' | 's' | 'u' | 'z' | 'i'))
                {
                    // `-l`/`--line-length` take a numeric operand that would
                    // shift the real script into the file operands, and an
                    // unlisted flag may hide another such value.
                    return false;
                }
            }
            continue;
        }
        positionals.push(s);
    }
    if skip_next {
        return false;
    }
    if inplace && ctx.tier != super::RoleTier::Actor {
        // Fixed roles get the plain read-only `sed`; in-place editing and its
        // backup-file surface stays on the interactive prompt.
        return false;
    }
    if !has_script_flag && let Some(script) = positionals.first().copied() {
        scripts.push(script);
    }
    if scripts.iter().any(|s| script_writes_or_execs(s)) {
        return false;
    }
    if scripts.iter().any(|s| script_reads_outside(s, cwd, ctx)) {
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
