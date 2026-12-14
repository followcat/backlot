//! Program-specific argument validation for the read-only classifier.

use std::path::{Path, PathBuf};

use crate::readonly_flags::validate_program_flags;
use crate::readonly_path::{check_path, obvious_path};
use crate::readonly_scan::{ProgramScan, scan_program};

pub(super) fn check_all(
    paths: impl IntoIterator<Item = String>,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    for path in paths {
        if path != "-" {
            check_path(&path, cwd, roots, home)?;
        }
    }
    Ok(())
}

pub(super) fn check_obvious(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    for arg in args {
        if obvious_path(arg) {
            check_path(arg, cwd, roots, home)?;
        }
    }
    Ok(())
}

fn jq_filter_uses_env(filter: &str) -> bool {
    let chars: Vec<char> = filter.chars().collect();
    for i in 0..chars.len() {
        let dollar_env = chars[i] == '$'
            && chars.get(i + 1) == Some(&'E')
            && chars.get(i + 2) == Some(&'N')
            && chars.get(i + 3) == Some(&'V');
        let bare_env = chars[i] == 'e'
            && chars.get(i + 1) == Some(&'n')
            && chars.get(i + 2) == Some(&'v')
            && (i == 0 || !chars[i - 1].is_ascii_alphanumeric() && chars[i - 1] != '_')
            && chars
                .get(i + 3)
                .is_none_or(|c| !c.is_ascii_alphanumeric() && *c != '_');
        if dollar_env || bare_env {
            return true;
        }
    }
    false
}

const MAX_JQ_FILTER_FILE_BYTES: u64 = 256 * 1024;

fn check_jq(
    scan: ProgramScan,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let mut paths = scan.flag_values(&["-L", "--library-path"]);
    let script_file = scan.has_flag("-f") || scan.has_flag("--from-file");
    if script_file
        && scan.positionals.is_empty()
        && !scan.has_flag("--help")
        && !scan.has_flag("--version")
    {
        return Err("jq -f/--from-file requires a filter file");
    }
    if script_file && let Some(filter_file) = scan.positionals.first() {
        if filter_file == "-" || crate::readonly_path::globbed(filter_file) {
            return Err("jq -f/--from-file filter path cannot be verified");
        }
        check_path(filter_file, cwd, roots, home)?;
        let resolved = crate::readonly_path::resolve_arg(filter_file, cwd, home)?;
        let meta = std::fs::metadata(&resolved)
            .map_err(|_| "jq -f/--from-file filter file cannot be read")?;
        if !meta.is_file() || meta.len() > MAX_JQ_FILTER_FILE_BYTES {
            return Err("jq -f/--from-file filter file cannot be verified");
        }
        let body = std::fs::read_to_string(&resolved)
            .map_err(|_| "jq -f/--from-file filter file cannot be read")?;
        if jq_filter_uses_env(&body) {
            return Err("jq filters cannot read the environment");
        }
    } else if !script_file
        && let Some(filter) = scan.positionals.first()
        && jq_filter_uses_env(filter)
    {
        return Err("jq filters cannot read the environment");
    }
    paths.extend(scan.positionals.into_iter().skip(usize::from(!script_file)));
    check_all(paths, cwd, roots, home)
}

fn format_has_env(spec: &str) -> bool {
    spec.split(|c: char| c == ',' || c.is_whitespace())
        .any(|field| {
            let lhs = field.split(['=', ':']).next().unwrap_or_default();
            lhs.trim_start_matches(['+', '-'])
                .to_ascii_lowercase()
                .starts_with("env")
        })
}

/// Rejects empty, malformed, `e`, or `env*` sort keys when validating `ps -e --sort`.
fn valid_ps_sort_spec(spec: &str) -> bool {
    !spec.is_empty()
        && spec.split(',').all(|item| {
            let key = item.strip_prefix(['+', '-']).unwrap_or(item);
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'%'))
                && !key.eq_ignore_ascii_case("e")
                && !key.to_ascii_lowercase().starts_with("env")
        })
}

fn is_positive_int(val: Option<&str>) -> bool {
    val.is_some_and(|v| v.parse::<usize>().is_ok_and(|n| n > 0))
}

/// Narrows `ps -e` to a strict safe-shape allowlist so `procps-ng` cannot
/// silently fall back to BSD parsing (where `e` dumps process environments).
fn check_ps_e(scan: &ProgramScan) -> Result<(), &'static str> {
    if !scan.positionals.is_empty() {
        return Err("ps -e cannot take positional arguments");
    }
    let mut e_count = 0usize;
    let mut preset_count = 0usize;
    let mut custom_count = 0usize;
    let mut width_short_count = 0usize;
    let mut forest_count = 0usize;
    let mut header_count = 0usize;
    let mut sort_count = 0usize;
    let mut cols_count = 0usize;
    let mut lines_count = 0usize;

    for f in &scan.flags {
        if !f.name.starts_with('-') {
            return Err("ps -e cannot mix with BSD bare options");
        }
        let val = f
            .attached
            .as_deref()
            .or(f.values.first().map(String::as_str));
        match f.name.as_str() {
            "-e" => e_count += 1,
            "-f" | "-F" | "-l" | "-j" => preset_count += 1,
            "-o" | "--format" => custom_count += 1,
            "-w" => width_short_count += 1,
            "-H" | "--forest" => forest_count += 1,
            "--headers" | "--no-headers" => header_count += 1,
            "--cols" | "--columns" | "--width" => {
                cols_count += 1;
                if !is_positive_int(val) {
                    return Err("ps dimension flag requires a positive integer");
                }
            }
            "--lines" | "--rows" => {
                lines_count += 1;
                if !is_positive_int(val) {
                    return Err("ps dimension flag requires a positive integer");
                }
            }
            "--sort" => {
                sort_count += 1;
                if !val.is_some_and(valid_ps_sort_spec) {
                    return Err("ps -e --sort requires a safe sort key");
                }
            }
            _ => return Err("ps -e flag combination is not on the safe allowlist"),
        }
    }

    if e_count != 1 {
        return Err("ps -e must specify -e exactly once");
    }
    if preset_count + custom_count > 1 {
        return Err("ps -e allows at most one output format option");
    }
    if (width_short_count > 0 && cols_count > 0)
        || width_short_count > 2
        || forest_count > 1
        || header_count > 1
        || sort_count > 1
        || cols_count > 1
        || lines_count > 1
    {
        return Err("ps -e rejects duplicate or conflicting modifier flags");
    }
    Ok(())
}

/// `ps` is read-only only when it cannot print process environments.
/// BSD option letters are checked upfront in `readonly_scan`; `-o`/`-O`/`o`/`O`/
/// `--format` output fields, `-e` safe shapes, and remaining positionals are
/// checked here.
fn check_ps(
    args: &[String],
    scan: &ProgramScan,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    for spec in scan.flag_values(&["-o", "-O", "o", "O", "--format"]) {
        if format_has_env(&spec) {
            return Err("ps output format prints process environments");
        }
    }
    if scan.has_flag("-e") {
        check_ps_e(scan)?;
    }
    for a in &scan.positionals {
        if a.is_empty() || !a.bytes().all(|b| b.is_ascii_digit()) {
            return Err("unrecognised non-numeric ps positional");
        }
    }
    check_obvious(args, cwd, roots, home)
}

fn is_pos_line_number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.bytes().any(|b| b != b'0')
}

/// Strictly allow `sed -n` scripts composed only of `;`-separated positive
/// numeric line or range print clauses (e.g. `1,20p` or `10p;20,30p`).
fn is_numeric_sed_print_script(script: &str) -> bool {
    !script.is_empty()
        && script.split(';').all(|clause| {
            let Some(addr) = clause.strip_suffix('p') else {
                return false;
            };
            match addr.split_once(',') {
                Some((start, end)) => is_pos_line_number(start) && is_pos_line_number(end),
                None => is_pos_line_number(addr),
            }
        })
}

fn check_sed(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let [mode, script, rest @ ..] = args else {
        return Err("sed is read-only only as `sed -n <numeric-print-script> [files...]`");
    };
    if !matches!(mode.as_str(), "-n" | "--quiet" | "--silent") {
        return Err("sed requires -n/--quiet/--silent to be read-only");
    }
    if !is_numeric_sed_print_script(script) {
        return Err("sed script must contain only numeric line-range print clauses");
    }
    let (files, allow_dash) = match rest.first().map(String::as_str) {
        Some("--") => (&rest[1..], true),
        _ => (rest, false),
    };
    for file in files {
        if !allow_dash && file.starts_with('-') {
            return Err("extra sed option is not read-only");
        }
        check_path(file, cwd, roots, home)?;
    }
    Ok(())
}

fn check_pwd(args: &[String]) -> Result<(), &'static str> {
    if args.iter().all(|a| matches!(a.as_str(), "-L" | "-P")) {
        Ok(())
    } else {
        Err("pwd flag or operand is not read-only")
    }
}

fn check_date(args: &[String]) -> Result<(), &'static str> {
    let mut saw_fmt = false;
    for a in args {
        let s = a.as_str();
        if matches!(
            s,
            "-u" | "--utc"
                | "--universal"
                | "-R"
                | "--rfc-email"
                | "--rfc-2822"
                | "-I"
                | "--iso-8601"
        ) {
            continue;
        }
        if let Some(val) = s
            .strip_prefix("--iso-8601=")
            .or_else(|| s.strip_prefix("-I"))
            && !val.is_empty()
            && val.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
        {
            continue;
        }
        if s.starts_with('+') && !saw_fmt {
            saw_fmt = true;
            continue;
        }
        return Err("date flag or operand is not read-only");
    }
    Ok(())
}

fn check_python_version(args: &[String]) -> Result<(), &'static str> {
    if matches!(args, [flag] if matches!(flag.as_str(), "-V" | "--version")) {
        Ok(())
    } else {
        Err("only python -V/--version is read-only")
    }
}

fn check_printf(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    if let Some(first) = args.first()
        && first.starts_with('-')
        && first != "--"
    {
        return Err("printf options (such as -v) are not read-only");
    }
    check_obvious(args, cwd, roots, home)
}

fn check_shell_syntax_check(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let file = match args {
        [flag, path] if flag == "-n" && !path.starts_with('-') => path.as_str(),
        [flag, sep, path] if flag == "-n" && sep == "--" => path.as_str(),
        _ => return Err("only sh/bash -n <file> is read-only"),
    };
    check_path(file, cwd, roots, home)
}

pub(crate) fn is_readonly_program(prog: &str) -> bool {
    matches!(
        prog,
        "ls" | "cat"
            | "head"
            | "tail"
            | "sed"
            | "wc"
            | "rg"
            | "grep"
            | "fd"
            | "find"
            | "du"
            | "df"
            | "which"
            | "test"
            | "["
            | "stat"
            | "file"
            | "tree"
            | "sha256sum"
            | "jq"
            | "sort"
            | "uniq"
            | "cut"
            | "tr"
            | "echo"
            | "printf"
            | "nproc"
            | "free"
            | "pwd"
            | "date"
            | "python"
            | "python3"
            | "sh"
            | "bash"
            | "ps"
            | "tar"
            | "git"
            | "backlot"
    )
}

pub(crate) fn check_program(
    words: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let prog = words[0].as_str();
    if prog.is_empty() || prog.contains(['/', '\\']) {
        return Err("the program word is not a bare name");
    }
    if !is_readonly_program(prog) {
        return Err("program is not in the read-only set");
    }
    let args = &words[1..];
    if prog == "backlot" {
        if words[0] != "backlot" {
            return Err("backlot must be invoked by its bare name");
        }
        return crate::readonly_args_backlot::check_backlot(args, cwd, roots, home);
    }
    if crate::permit_rules::exec_action(prog, args) {
        return Err("an argument can execute or write");
    }
    match prog {
        "find" => return crate::readonly_fileargs::check_find(args, cwd, roots, home),
        "git" => return crate::readonly_git::check_git(args, cwd, roots, home),
        "sed" => return check_sed(args, cwd, roots, home),
        "pwd" => return check_pwd(args),
        "date" => return check_date(args),
        "python" | "python3" => return check_python_version(args),
        "sh" | "bash" => return check_shell_syntax_check(args, cwd, roots, home),
        "printf" => return check_printf(args, cwd, roots, home),
        "which" | "echo" | "nproc" | "free" | "tr" => {
            return check_obvious(args, cwd, roots, home);
        }
        _ => {}
    }
    let scan = scan_program(prog, args)?;
    validate_program_flags(prog, &scan)?;
    match prog {
        "rg" | "grep" | "fd" => {
            crate::readonly_fileargs::check_pattern_reader(prog, scan, cwd, roots, home)
        }
        "jq" => check_jq(scan, cwd, roots, home),
        "tar" => crate::readonly_tar::check_tar(&scan, cwd, roots, home),
        "sort" => {
            let mut paths = scan.flag_values(&["--random-source"]);
            paths.extend(scan.positionals);
            check_all(paths, cwd, roots, home)
        }
        "uniq" => {
            if scan.positionals.len() > 1 {
                return Err("uniq's second file operand is an output");
            }
            check_all(scan.positionals, cwd, roots, home)
        }
        "tree" => check_all(scan.positionals, cwd, roots, home),
        "file" => {
            for spec in scan.flag_values(&["-m", "--magic-file"]) {
                for seg in spec.split(':') {
                    if seg.is_empty() {
                        return Err("file magic file path entry cannot be empty");
                    }
                    check_path(seg, cwd, roots, home)?;
                }
            }
            check_all(scan.positionals, cwd, roots, home)
        }
        "ls" | "cat" | "head" | "tail" | "wc" | "du" | "df" | "stat" | "cut" | "sha256sum" => {
            check_all(scan.positionals, cwd, roots, home)
        }
        "test" | "[" => check_all(
            scan.positionals
                .into_iter()
                .filter(|a| a != "]")
                .collect::<Vec<_>>(),
            cwd,
            roots,
            home,
        ),
        "ps" => check_ps(args, &scan, cwd, roots, home),
        _ => Err("program is not in the read-only set"),
    }
}
