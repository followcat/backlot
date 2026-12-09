//! Read-only validation for `tar` archive listing commands.

use std::path::{Path, PathBuf};

use crate::readonly_args::check_all;
use crate::readonly_path::{check_cwd, check_path, globbed, resolve_arg};
use crate::readonly_scan::ProgramScan;

pub(super) fn check_tar(
    scan: &ProgramScan,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    if !(scan.has_flag("-t") || scan.has_flag("--list")) {
        return Err("only tar's list mode is read-only");
    }
    let dir_shifts = scan.flag_values(&["-C", "--directory"]);
    let archives = scan.flag_values(&["-f", "--file"]);
    let paths: Vec<String> = dir_shifts
        .iter()
        .chain(archives.iter())
        .chain(scan.positionals.iter())
        .cloned()
        .collect();
    if paths.iter().any(|p| p != "-" && p.contains(':')) {
        return Err("a colon in a tar operand can select a remote archive");
    }
    let mut check_cwds = vec![cwd.to_path_buf()];
    let mut cur = cwd.to_path_buf();
    for d in &dir_shifts {
        if globbed(d) {
            return Err("glob in tar -C directory is not checked");
        }
        check_path(d, &cur, roots, home)?;
        cur = resolve_arg(d, &cur, home)?;
        check_cwd(&cur, roots)?;
        check_cwds.push(cur.clone());
    }
    for base in check_cwds {
        check_all(paths.iter().cloned(), &base, roots, home)?;
    }
    Ok(())
}
