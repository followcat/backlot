//! Filesystem-operand extraction for the structured read-only
//! programs `find` and the pattern readers (`rg`, `grep`, `fd`).
//! `jq` lives in `readonly_args`, `git` in `readonly_git`, and `tar` in `readonly_tar`.

use std::path::{Path, PathBuf};

use crate::readonly_args::check_all;
use crate::readonly_path::{check_cwd, check_path, globbed, resolve_arg};
use crate::readonly_scan::ProgramScan;

pub(super) fn check_find(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    if args.iter().any(|a| {
        a == "-fls"
            || a == "-follow"
            || a.starts_with("-files0-from")
            || a.starts_with("--files0-from")
    }) {
        return Err("find option writes a file, follows symlinks, or reads indirect paths");
    }
    let mut paths = Vec::new();
    let mut i = 0;
    // GNU find's global options precede the path list.
    while i < args.len() {
        match args[i].as_str() {
            "-H" | "-P" => i += 1,
            "-L" => return Err("find -L follows symlinks out of roots"),
            "-D" if i + 1 < args.len() => i += 2,
            "-D" => return Err("find -D requires a debug mode"),
            a if a.starts_with("-O") => i += 1,
            _ => break,
        }
    }
    let after_dd = args.get(i).map(String::as_str) == Some("--");
    if after_dd {
        i += 1;
        if args.get(i).is_some_and(|a| a.starts_with('-')) {
            return Err("find path starting with '-' after -- is not read-only checkable");
        }
    }
    while i < args.len()
        && !args[i].starts_with('-')
        && !matches!(args[i].as_str(), "(" | "!" | ")" | ",")
    {
        paths.push(args[i].clone());
        i += 1;
    }
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-samefile" || a == "-anewer" || a == "-cnewer" || a.starts_with("-newer") {
            let Some(ref_path) = args.get(i + 1) else {
                return Err("find file-reference predicate requires a path");
            };
            paths.push(ref_path.clone());
            i += 2;
            continue;
        }
        if matches!(
            a,
            "-name"
                | "-iname"
                | "-path"
                | "-ipath"
                | "-wholename"
                | "-iwholename"
                | "-lname"
                | "-ilname"
                | "-regex"
                | "-iregex"
                | "-fstype"
                | "-user"
                | "-group"
                | "-uid"
                | "-gid"
                | "-type"
                | "-xtype"
                | "-perm"
                | "-size"
                | "-maxdepth"
                | "-mindepth"
                | "-mtime"
                | "-atime"
                | "-ctime"
                | "-mmin"
                | "-amin"
                | "-cmin"
                | "-used"
                | "-links"
                | "-inum"
        ) && i + 1 < args.len()
        {
            i += 2;
            continue;
        }
        i += 1;
    }
    check_all(paths, cwd, roots, home)
}

fn fd_base_dir(
    scan: &ProgramScan,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<PathBuf, &'static str> {
    let dirs = scan.flag_values(&["--base-directory"]);
    if dirs.len() > 1 {
        return Err("ambiguous or globbed fd --base-directory");
    }
    let Some(d) = dirs.first() else {
        return Ok(cwd.to_path_buf());
    };
    if globbed(d) {
        return Err("ambiguous or globbed fd --base-directory");
    }
    check_path(d, cwd, roots, home)?;
    let resolved = resolve_arg(d, cwd, home)?;
    check_cwd(&resolved, roots)?;
    Ok(resolved)
}

pub(super) fn check_pattern_reader(
    prog: &str,
    scan: ProgramScan,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    if prog == "grep" && scan.has_flag("--dereference-recursive") {
        return Err("grep --dereference-recursive follows symlinks out of roots");
    }
    let effective_cwd = if prog == "fd" {
        fd_base_dir(&scan, cwd, roots, home)?
    } else {
        cwd.to_path_buf()
    };

    let flag_files = if prog == "fd" {
        Vec::new()
    } else {
        scan.flag_values(&["-f", "--file"])
    };
    let search_paths = if prog == "fd" {
        scan.flag_values(&["--search-path"])
    } else {
        Vec::new()
    };
    let pattern_supplied = (prog != "fd"
        && (scan.has_flag("-e")
            || scan.has_flag("--regexp")
            || scan.has_flag("-f")
            || scan.has_flag("--file")))
        || (prog == "rg"
            && (scan.has_flag("--files")
                || scan.has_flag("--type-list")
                || scan.has_flag("--generate")));

    for f in &flag_files {
        check_path(f, cwd, roots, home)?;
        if effective_cwd != cwd {
            check_path(f, &effective_cwd, roots, home)?;
        }
    }
    let start = if pattern_supplied {
        0
    } else {
        1.min(scan.positionals.len())
    };
    for p in search_paths
        .into_iter()
        .chain(scan.positionals.into_iter().skip(start))
    {
        if p == "-" {
            continue;
        }
        check_path(&p, &effective_cwd, roots, home)?;
        if effective_cwd != cwd && globbed(&p) {
            check_path(&p, cwd, roots, home)?;
        }
    }
    Ok(())
}
