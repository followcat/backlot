//! Proof for `sed`: script write/exec commands, script files, and targets.

use std::path::Path;

use super::AllowCtx;
use super::paths::inside_roots;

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
    "--line-length",
];

fn script_writes_or_execs(script: &str) -> bool {
    let chars: Vec<char> = script.chars().collect();
    let mut escaped = false;
    for (idx, c) in chars.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if *c == '\\' {
            escaped = true;
            continue;
        }
        // `w`/`W` write a named file from a script. Conservative: any
        // unescaped occurrence asks, including one inside a regex or an
        // `s///` replacement, where a false ask beats a missed write.
        if matches!(*c, 'w' | 'W') {
            return true;
        }
        if *c == '/' {
            // Substitution exec flag: `s/a/b/e` or `s/a/b/ge`.
            let run: String = chars
                .iter()
                .skip(idx + 1)
                .take(8)
                .take_while(|f| "gimnp0123456789e".contains(**f))
                .copied()
                .collect();
            let after = chars.get(idx + 1 + run.len()).copied();
            if run.contains('e') && after.is_none_or(|n| matches!(n, ';' | '\n' | '}')) {
                return true;
            }
        }
        if *c == 'e' {
            // Standalone `e` command, possibly behind an address (`1e cmd`).
            let boundary = idx == 0
                || chars[idx - 1].is_whitespace()
                || matches!(chars[idx - 1], ';' | '{' | '}' | ',' | '$' | '/')
                || chars[idx - 1].is_ascii_digit();
            let after = chars.get(idx + 1).copied();
            if boundary && after.is_none_or(|n| n.is_whitespace() || matches!(n, ';' | '}' | '\n'))
            {
                return true;
            }
        }
    }
    false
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
                if cluster.contains('i') {
                    inplace = true;
                }
                if cluster.contains('e') {
                    // A clustered `-e` cannot be separated from other flags.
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
    if !has_script_flag && let Some(script) = positionals.first().copied() {
        scripts.push(script);
    }
    if scripts.iter().any(|s| script_writes_or_execs(s)) {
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
