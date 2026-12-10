//! Read-only validation for `git` commands, including ordered `-C`
//! directory shifts, delayed `--git-dir`/`--work-tree` checks, implicit
//! `--no-index` detection, and outer-cwd glob validation.

use std::path::{Path, PathBuf};

use crate::permit_cmd::secret_path;
use crate::readonly_git_flags::{
    BRANCH_MUTATIONS, GitLongKind, GitShortKind, git_long_kind, git_short_kind,
};
use crate::readonly_path::{check_cwd, check_path, globbed, obvious_path, resolve_arg};

fn check_rev_path(
    token: &str,
    effective_cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let mut candidates = [None; 4];
    candidates[0] = token
        .strip_prefix(':')
        .map(|rest| rest.split_once(':').map_or(rest, |(_, p)| p));
    candidates[1] = token.split_once(':').map(|(_, p)| p);
    candidates[2] = token.rsplit_once(':').map(|(_, p)| p);
    candidates[3] = token.split_once("}:").map(|(_, p)| p);
    for git_path in candidates.into_iter().flatten() {
        if git_path.is_empty() {
            continue;
        }
        let rooted = Path::new("/").join(git_path.trim_start_matches('/'));
        if secret_path(&rooted) {
            return Err("git revision path names a secret");
        }
        check_path(git_path, effective_cwd, roots, home)?;
    }
    Ok(())
}

fn check_git_short(
    sub: &str,
    rest: &[String],
    idx_in_rest: usize,
    effective_cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<usize, &'static str> {
    let arg = rest[idx_in_rest].as_str();
    if matches!(sub, "log" | "show" | "blame")
        && arg.len() > 1
        && arg[1..].bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(1);
    }
    let consume_next = |missing_err: &'static str| -> Result<&String, &'static str> {
        let Some(next) = rest.get(idx_in_rest + 1) else {
            return Err(missing_err);
        };
        if next == "--" {
            return Err("git option argument cannot be '--'");
        }
        Ok(next)
    };
    for (idx, c) in arg[1..].char_indices() {
        let tail = &arg[1 + idx + c.len_utf8()..];
        let Some(kind) = git_short_kind(sub, c) else {
            return Err("unrecognised git short option");
        };
        match kind {
            GitShortKind::Boolean => {}
            GitShortKind::OptAttached => break,
            GitShortKind::TakesValue => {
                if tail.is_empty() {
                    consume_next("git option requires a value")?;
                    return Ok(2);
                }
                break;
            }
            GitShortKind::LineRange => {
                let (spec, step) = if tail.is_empty() {
                    (consume_next("git -L requires a line range")?.as_str(), 2)
                } else {
                    (tail, 1)
                };
                if sub != "blame" && !spec.contains(':') {
                    return Err("git -L line range must name a safe repo path");
                }
                if spec.contains(':') {
                    check_rev_path(spec, effective_cwd, roots, home)?;
                }
                return Ok(step);
            }
        }
    }
    Ok(1)
}

fn check_operand(
    token: &str,
    cwd: &Path,
    effective_cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    check_path(token, effective_cwd, roots, home)?;
    if effective_cwd != cwd && globbed(token) {
        check_path(token, cwd, roots, home)?;
    }
    Ok(())
}

pub(super) fn check_git(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let mut effective_cwd = cwd.to_path_buf();
    let mut repo_opts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-C" => {
                let Some(dir) = args.get(i + 1) else {
                    return Err("git location option is incomplete");
                };
                if dir == "--" {
                    return Err("git location option cannot be '--'");
                }
                if globbed(dir) {
                    return Err("glob in git -C path is not checked");
                }
                check_path(dir, &effective_cwd, roots, home)?;
                effective_cwd = resolve_arg(dir, &effective_cwd, home)?;
                check_cwd(&effective_cwd, roots)?;
                i += 2;
            }
            "--git-dir" | "--work-tree" => {
                let Some(val) = args.get(i + 1) else {
                    return Err("git location option is incomplete");
                };
                if val == "--" {
                    return Err("git location option cannot be '--'");
                }
                if globbed(val) {
                    return Err("glob in git repository path is not checked");
                }
                repo_opts.push(val.clone());
                i += 2;
            }
            "-c" | "--config-env" => {
                return Err("git config overrides are not read-only-checked");
            }
            "--no-pager"
            | "--literal-pathspecs"
            | "--glob-pathspecs"
            | "--noglob-pathspecs"
            | "--icase-pathspecs"
            | "--no-optional-locks" => i += 1,
            _ if a.starts_with("--git-dir=") || a.starts_with("--work-tree=") => {
                let val = a.split_once('=').map(|(_, v)| v).unwrap_or_default();
                if globbed(val) {
                    return Err("glob in git repository path is not checked");
                }
                repo_opts.push(val.to_string());
                i += 1;
            }
            _ if a.starts_with('-') => return Err("unrecognised git global option"),
            _ => break,
        }
    }
    for opt in &repo_opts {
        check_path(opt, &effective_cwd, roots, home)?;
    }

    let Some(sub) = args.get(i).map(String::as_str) else {
        return Err("git without a read subcommand");
    };
    if !matches!(
        sub,
        "log"
            | "show"
            | "diff"
            | "status"
            | "branch"
            | "rev-parse"
            | "ls-files"
            | "blame"
            | "describe"
            | "cat-file"
            | "merge-base"
            | "rev-list"
    ) {
        return Err("not a read-only git subcommand");
    }
    let rest = &args[i + 1..];
    let mut branch_has_list = false;
    let mut branch_has_show_current = false;
    let mut branch_other_flags = false;
    let mut branch_positionals = 0usize;
    let mut cat_file_flags = 0usize;
    let mut cat_file_positionals = 0usize;
    let mut no_index = false;
    let mut after_dashdash = false;
    let mut j = 0;
    while j < rest.len() {
        let a = rest[j].as_str();
        if !after_dashdash && a == "--" {
            after_dashdash = true;
            j += 1;
            continue;
        }
        if !after_dashdash && a.starts_with('-') {
            if a == "--textconv"
                || a.starts_with("--textconv=")
                || a == "--ext-diff"
                || a.starts_with("--ext-diff=")
                || a == "--output"
                || a.starts_with("--output=")
            {
                return Err("git external helper or output option is not read-only");
            }
            if sub == "branch"
                && (BRANCH_MUTATIONS.contains(&a)
                    || (!a.starts_with("--")
                        && a[1..].chars().any(|c| {
                            matches!(c, 'd' | 'D' | 'm' | 'M' | 'c' | 'C' | 'u' | 'f' | 't')
                        })))
            {
                return Err("git branch mutation flags are not read-only");
            }
            if a.starts_with("--") {
                let (flag, eq_val) = match a.split_once('=') {
                    Some((k, v)) => (k, Some(v)),
                    None => (a, None),
                };
                let Some(kind) = git_long_kind(sub, flag) else {
                    return Err("unrecognised git subcommand option");
                };
                if flag == "--no-index" {
                    no_index = true;
                }
                if sub == "branch" {
                    if flag == "--list" {
                        branch_has_list = true;
                    } else if flag == "--show-current" {
                        branch_has_show_current = true;
                    } else {
                        branch_other_flags = true;
                    }
                }
                if eq_val.is_none() {
                    match kind {
                        GitLongKind::Value => {
                            let Some(next) = rest.get(j + 1) else {
                                return Err("git option requires a value");
                            };
                            if next == "--" {
                                return Err("git option argument cannot be '--'");
                            }
                            j += 2;
                            continue;
                        }
                        GitLongKind::OptionalValue => {
                            if let Some(next) = rest.get(j + 1) {
                                if next.starts_with('-') {
                                    return Err("git option argument cannot start with '-'");
                                }
                                j += 2;
                                continue;
                            }
                        }
                        GitLongKind::Boolean => {}
                    }
                }
                j += 1;
                continue;
            }
            if sub == "branch" {
                for c in a[1..].chars() {
                    if c == 'l' {
                        branch_has_list = true;
                    } else if matches!(c, 'a' | 'r' | 'v' | 'i' | 'q') {
                        branch_other_flags = true;
                    } else {
                        return Err("unrecognised git branch short option");
                    }
                }
                j += 1;
                continue;
            }
            if sub == "cat-file" {
                cat_file_flags += a[1..].chars().count();
            }
            j += check_git_short(sub, rest, j, &effective_cwd, roots, home)?;
            continue;
        }
        if sub == "branch" {
            branch_positionals += 1;
        }
        if sub == "cat-file" {
            cat_file_positionals += 1;
        }
        let rooted = Path::new("/").join(a.trim_start_matches('/'));
        let exists_as_path = effective_cwd.join(a).symlink_metadata().is_ok();
        if !after_dashdash && !a.starts_with(['/', '.', '~']) && a.contains(':') {
            check_rev_path(a, &effective_cwd, roots, home)?;
            if !(no_index || exists_as_path) {
                j += 1;
                continue;
            }
        }
        if after_dashdash
            || no_index
            || obvious_path(a)
            || globbed(a)
            || secret_path(&rooted)
            || exists_as_path
        {
            check_operand(a, cwd, &effective_cwd, roots, home)?;
        }
        j += 1;
    }
    if sub == "branch" {
        let show_current_only = branch_has_show_current
            && !branch_has_list
            && !branch_other_flags
            && branch_positionals == 0;
        if !(branch_has_list || show_current_only) {
            return Err("git branch is read-only only with --list or --show-current");
        }
    }
    if sub == "cat-file" && (after_dashdash || cat_file_flags != 1 || cat_file_positionals != 1) {
        return Err("git cat-file is read-only only with one of -t/-s/-e/-p and one object");
    }
    Ok(())
}
