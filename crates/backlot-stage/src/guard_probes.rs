//! Read-only probe exemptions and noisy-probe suppression helpers for the
//! outward-action guard (`guard.rs`, `guard_git.rs`).

use std::fs::{self, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use crate::cli::Env;
use crate::design_doc::atomic_write;
use crate::guard::studio_role_from_env;
use crate::guard_git::GitContext;
use crate::guard_git_env::check_git_config_env;
use crate::guard_git_parse::{GitParsed, is_read_only_git_branch, parse_git_invocation};

const SUPPRESSED_FILE: &str = "suppressed-probes";
const SUPPRESSED_LOCK: &str = "suppressed-probes.lock";
pub(crate) const REFUSAL_TURN_FLOOD_CAP: usize = 10;

fn has_git_env_path(env: &Env) -> bool {
    ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"]
        .iter()
        .any(|k| env.get(k).is_some_and(|s| !s.trim().is_empty()))
}

fn has_external_git_config_file(env: &Env) -> bool {
    ["GIT_CONFIG", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"]
        .iter()
        .any(|k| {
            env.get(k)
                .map(str::trim)
                .is_some_and(|v| !v.is_empty() && v != "/dev/null")
        })
}

fn has_no_git_overrides(parsed: &GitParsed, env: &Env) -> bool {
    parsed.c_dirs.is_empty()
        && parsed.git_dir_flags.is_empty()
        && parsed.work_tree_flags.is_empty()
        && parsed.c_configs.is_empty()
        && parsed.config_envs.is_empty()
        && !parsed.exec_path_override
        && parsed.unknown_global_opt.is_none()
        && !has_git_env_path(env)
}

/// Non-repository git metadata queries (`--version`, `-v`, `--help`, `-h`,
/// `version`, `help`, path help flags) that neither read nor modify a repo.
pub(crate) fn is_benign_git_meta(args: &[String], parsed: &GitParsed, env: &Env) -> bool {
    if !has_no_git_overrides(parsed, env) {
        return false;
    }
    if matches!(parsed.subcmd.as_deref(), Some("version" | "help")) {
        return true;
    }
    if parsed.subcmd.is_some() || args.is_empty() {
        return false;
    }
    let mut saw_meta = false;
    for a in args {
        if a == "--" {
            return false;
        }
        if matches!(
            a.as_str(),
            "-v" | "--version" | "-h" | "--help" | "--html-path" | "--man-path" | "--info-path"
        ) {
            saw_meta = true;
        } else {
            return false;
        }
    }
    saw_meta
}

/// Layout-only `git rev-parse` probes (`--show-toplevel`, `--git-dir`,
/// `--is-inside-work-tree`, ...) without `-C`, `--git-dir`, `--work-tree`,
/// or `GIT_DIR`/`GIT_WORK_TREE` escapes.
pub(crate) fn is_benign_rev_parse_probe(parsed: &GitParsed, ctx: &GitContext<'_>) -> bool {
    if parsed.subcmd.as_deref() != Some("rev-parse")
        || !has_no_git_overrides(parsed, ctx.env)
        || has_external_git_config_file(ctx.env)
        || check_git_config_env(ctx.env, ctx.cwd, ctx.role_dir, &[]).is_err()
        || parsed.sub_args.is_empty()
    {
        return false;
    }
    parsed.sub_args.iter().all(|a| {
        matches!(
            a.as_str(),
            "--show-toplevel"
                | "--git-dir"
                | "--git-common-dir"
                | "--absolute-git-dir"
                | "--is-inside-work-tree"
                | "--is-inside-git-dir"
                | "--is-bare-repository"
                | "--is-shallow-repository"
                | "--show-prefix"
                | "--show-cdup"
                | "--show-superproject-working-tree"
                | "--shared-index-path"
                | "--local-env-vars"
                | "-q"
                | "--quiet"
        ) || a.starts_with("--path-format=")
    })
}

fn is_read_only_git_grep(args: &[String]) -> bool {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if a.starts_with("--") {
            let (flag, has_eq) = match a.split_once('=') {
                Some((k, _)) => (k, true),
                None => (a, false),
            };
            if "--open-files-in-pager".starts_with(flag) && flag.len() >= 4 {
                return false;
            }
            if !has_eq
                && matches!(
                    flag,
                    "--regexp"
                        | "--file"
                        | "--max-count"
                        | "--max-depth"
                        | "--threads"
                        | "--after-context"
                        | "--before-context"
                        | "--context"
                        | "--parent-basename"
                )
            {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if a.starts_with('-') && a != "-" {
            let mut step = 1usize;
            let mut chars = a[1..].chars();
            while let Some(c) = chars.next() {
                if c == 'O' {
                    return false;
                }
                if matches!(c, 'e' | 'f' | 'm' | 'A' | 'B' | 'C') {
                    if chars.as_str().is_empty() {
                        step = 2;
                    }
                    break;
                }
            }
            i += step;
            continue;
        }
        i += 1;
    }
    true
}

fn is_read_only_git_config(args: &[String]) -> bool {
    let mut read_mode = false;
    let mut saw_subcmd = false;
    let mut after_dd = false;
    let mut pos_after_dd = 0usize;
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if after_dd {
            pos_after_dd += 1;
            i += 1;
            continue;
        }
        if a == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            let (flag, has_eq) = match a.split_once('=') {
                Some((k, _)) => (k, true),
                None => (a, false),
            };
            match flag {
                "--list" | "--get" | "--get-all" | "--get-regexp" | "--get-urlmatch" => {
                    if has_eq {
                        return false;
                    }
                    read_mode = true;
                    i += 1;
                }
                "--file"
                | "--add"
                | "--unset"
                | "--unset-all"
                | "--replace-all"
                | "--edit"
                | "--rename-section"
                | "--remove-section"
                | "--comment" => return false,
                "--type" | "--default" | "--value" | "--url" => {
                    if has_eq {
                        i += 1;
                    } else {
                        if args.get(i + 1).is_none() {
                            return false;
                        }
                        i += 2;
                    }
                }
                "--local"
                | "--global"
                | "--system"
                | "--worktree"
                | "--includes"
                | "--no-includes"
                | "--show-origin"
                | "--show-scope"
                | "--null"
                | "--bool"
                | "--int"
                | "--bool-or-int"
                | "--bool-or-str"
                | "--path"
                | "--expiry-date"
                | "--no-type"
                | "--name-only"
                | "--fixed-value"
                | "--all"
                | "--regexp" => {
                    i += 1;
                }
                _ => return false,
            }
            continue;
        }
        if a.starts_with('-') && a != "-" {
            for c in a[1..].chars() {
                match c {
                    'l' => read_mode = true,
                    'z' => {}
                    _ => return false,
                }
            }
            i += 1;
            continue;
        }
        if !saw_subcmd && !read_mode {
            saw_subcmd = true;
            match a {
                "list" | "get" => {
                    read_mode = true;
                }
                "set" | "unset" | "rename-section" | "remove-section" | "edit" | "add"
                | "replace-all" | "unset-all" => return false,
                _ => {}
            }
        }
        i += 1;
    }
    read_mode && pos_after_dd <= 1
}

/// Pure local read-only git subcommands allowed across a studio's own worktrees
/// and bound repository directories.
pub(crate) fn is_read_only_git_cmd(parsed: &GitParsed) -> bool {
    if parsed
        .sub_args
        .iter()
        .any(|a| a == "--output" || a.starts_with("--output="))
    {
        return false;
    }
    match parsed.subcmd.as_deref() {
        Some(
            "status" | "log" | "show" | "diff" | "diff-index" | "diff-files" | "diff-tree"
            | "rev-parse" | "rev-list" | "ls-files" | "ls-tree" | "for-each-ref" | "show-ref"
            | "merge-base" | "cat-file" | "describe" | "shortlog" | "blame" | "check-ignore"
            | "count-objects" | "name-rev" | "cherry" | "range-diff" | "version" | "help",
        ) => true,
        Some("grep") => is_read_only_git_grep(&parsed.sub_args),
        Some("branch") => is_read_only_git_branch(&parsed.sub_args),
        Some("symbolic-ref") => {
            crate::guard_git_parse::is_read_only_git_symbolic_ref(&parsed.sub_args)
        }
        Some("remote") => {
            let mut pos = parsed
                .sub_args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .map(String::as_str);
            matches!(pos.next(), None | Some("get-url"))
        }
        Some("reflog") => {
            let action = parsed
                .sub_args
                .iter()
                .find(|a| !a.starts_with('-'))
                .map(String::as_str);
            matches!(action, None | Some("show" | "list" | "exists"))
        }
        Some("config") => is_read_only_git_config(&parsed.sub_args),
        _ => false,
    }
}

/// Resolve the studio directory from env or a role's `<studio>/roles/<role>` path.
pub(crate) fn studio_dir_from(role_dir: Option<&Path>, env: &Env) -> Option<PathBuf> {
    if crate::guard_machine::is_machine_role(env)
        && let Some(mb) = crate::guard_machine::machine_base_from_env(env, role_dir)
    {
        return Some(mb);
    }
    if let Some((sdir, _)) = studio_role_from_env(env) {
        return Some(sdir);
    }
    let rd = role_dir?;
    let roles_dir = rd.parent()?;
    (roles_dir.file_name().and_then(|n| n.to_str()) == Some("roles"))
        .then(|| roles_dir.parent().map(Path::to_path_buf))
        .flatten()
}

fn is_benign_config_override_rule(rule: &str) -> bool {
    let key_raw = rule
        .strip_prefix("git config override in GIT_CONFIG_PARAMETERS (")
        .or_else(|| rule.strip_prefix("git config override in GIT_CONFIG_* ("))
        .and_then(|rest| rest.strip_suffix(')'));
    let Some(key) = key_raw else {
        return false;
    };
    let lower = key.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "core.fsmonitor" | "core.hookspath" | "submodule.recurse"
    ) || lower.starts_with("alias.")
}

/// Whether a still-refused command is a harmless read-only git probe whose
/// `role.refused` and `outward action` events should be suppressed.
pub(crate) fn is_suppressed_probe_refusal(env: &Env, argv: &[String], rule: Option<&str>) -> bool {
    if argv.first().map(String::as_str) != Some("git") {
        return false;
    }
    let Some(rule) = rule else {
        return false;
    };
    if rule.contains("via alias") {
        return false;
    }
    let parsed = parse_git_invocation(&argv[1..]);
    if parsed.subcmd.as_deref() == Some("push")
        || crate::guard_git_parse::is_diff_no_index(&parsed)
        || !parsed
            .subcmd
            .as_deref()
            .is_none_or(|_| is_read_only_git_cmd(&parsed))
    {
        return false;
    }
    if !parsed.c_dirs.is_empty()
        || !parsed.git_dir_flags.is_empty()
        || !parsed.work_tree_flags.is_empty()
        || parsed.exec_path_override
        || has_git_env_path(env)
        || has_external_git_config_file(env)
    {
        return false;
    }
    rule == "git path outside work area" || is_benign_config_override_rule(rule)
}

/// Set `GIT_OPTIONAL_LOCKS=0` for read-only `git` commands running outside
/// the role's own worktree so status/diff probes in the studio repo or a
/// sibling worktree do not take the person's or another task's index lock.
pub(crate) fn should_disable_optional_locks(
    name: &str,
    args: &[String],
    cwd: &Path,
    env: &Env,
) -> bool {
    if name != "git" {
        return false;
    }
    let parsed = parse_git_invocation(args);
    if !is_read_only_git_cmd(&parsed) {
        return false;
    }
    let eff = crate::guard_git_env::normalize_resolve(
        cwd,
        &crate::guard_git_env::effective_cwd(cwd, &parsed.c_dirs),
    );
    let own_area = if crate::guard_machine::is_machine_role(env) {
        crate::guard_machine::machine_fast_work_area(
            env,
            crate::guard::role_dir_from_env(env).as_deref(),
        )
    } else {
        studio_role_from_env(env)
            .and_then(|(sdir, role)| crate::guard::fast_work_area(&sdir, &role))
    };
    match own_area {
        Some(own) => {
            let own_norm = crate::guard_git_env::normalize_resolve(cwd, &own);
            !crate::guard_git_env::path_inside(&eff, &[own_norm])
        }
        None => {
            studio_role_from_env(env).is_some()
                || crate::guard_machine::is_machine_role(env)
                || crate::guard::role_dir_from_env(env).is_some()
        }
    }
}

fn with_lock<T>(
    sdir: &Path,
    lock_name: &str,
    label: &str,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _ = fs::create_dir_all(sdir);
    let lock_f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(sdir.join(lock_name))
        .map_err(|e| format!("{label} lock: {e}"))?;
    #[cfg(unix)]
    if unsafe { libc::flock(lock_f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(format!("{label} flock failed"));
    }
    let out = f();
    #[cfg(unix)]
    unsafe {
        libc::flock(lock_f.as_raw_fd(), libc::LOCK_UN);
    }
    drop(lock_f);
    out
}

/// Atomically increment the studio's suppressed probe refusal counter.
pub(crate) fn record_suppressed_probe(sdir: &Path) -> Result<u64, String> {
    with_lock(sdir, SUPPRESSED_LOCK, "suppressed-probes", || {
        let next = read_suppressed_count(sdir).saturating_add(1);
        atomic_write(&sdir.join(SUPPRESSED_FILE), format!("{next}\n").as_bytes())
            .map_err(|e| format!("suppressed-probes write: {e}"))?;
        Ok(next)
    })
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct TurnRefusals {
    turn_seq: u64,
    counts: std::collections::BTreeMap<String, usize>,
}

/// Record one non-probe `Refused` hit in the role's current turn, resetting
/// counts on `turn_seq` change, and return the new hit count.
pub(crate) fn record_turn_refusal(
    sdir: &Path,
    role: &str,
    turn_seq: u64,
    rule: Option<&str>,
    command: &str,
) -> Result<usize, String> {
    let stem: String = role
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
                (b as char).to_string()
            } else {
                format!("_{b:02x}")
            }
        })
        .collect();
    let data_path = sdir.join(format!("refusal-turn-{stem}.json"));
    let lock_name = format!("refusal-turn-{stem}.lock");
    let key = rule.map_or_else(|| format!("c:{command}"), |r| format!("r:{r}"));
    with_lock(sdir, &lock_name, "refusal-turn", || {
        let mut data: TurnRefusals = fs::read_to_string(&data_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if data.turn_seq != turn_seq {
            data.turn_seq = turn_seq;
            data.counts.clear();
        }
        let next = data
            .counts
            .get(&key)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        data.counts.insert(key, next);
        let bytes = serde_json::to_vec(&data).map_err(|e| format!("refusal-turn encode: {e}"))?;
        atomic_write(&data_path, &bytes).map_err(|e| format!("refusal-turn write: {e}"))?;
        Ok(next)
    })
}

/// Read the studio's current suppressed probe refusal total (`0` if absent).
pub(crate) fn read_suppressed_count(sdir: &Path) -> u64 {
    fs::read_to_string(sdir.join(SUPPRESSED_FILE))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

pub(crate) fn add_studio_read_roots(
    ctx: &GitContext<'_>,
    work_roots: &mut Vec<PathBuf>,
    git_roots: &mut Vec<PathBuf>,
) {
    use crate::guard_git_env::normalize_resolve;
    if let Some(sdir) = studio_dir_from(ctx.role_dir, ctx.env) {
        let sw = normalize_resolve(ctx.cwd, &sdir.join("work"));
        work_roots.push(sw.clone());
        git_roots.push(sw);
    }
    if let Some(rr) = ctx.repo_root {
        let nrr = normalize_resolve(ctx.cwd, rr);
        work_roots.push(nrr.clone());
        git_roots.push(nrr);
    }
    for m in ctx.members {
        let nm = normalize_resolve(ctx.cwd, Path::new(m));
        work_roots.push(nm.clone());
        git_roots.push(nm);
    }
    for r in ctx.readonly_roots {
        let nr = normalize_resolve(ctx.cwd, r);
        work_roots.push(nr.clone());
        git_roots.push(nr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ro_git(args: &[&str]) -> bool {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        is_read_only_git_cmd(&parse_git_invocation(&owned))
    }

    #[test]
    fn h04_config_grep_and_reflog_readonly_hardening() {
        // git config writes / file overrides / post-`--` flag smuggling must return false.
        for bad in [
            &["config", "--local", "--", "core.k", "v", "-l"][..],
            &["config", "-f", "/outside/file", "-l"][..],
            &["config", "-f/outside/file", "-l"][..],
            &["config", "-lf", "/outside/file"][..],
            &["config", "--file", "/outside/file", "--list"][..],
            &["config", "--file=/outside/file", "--list"][..],
            &["config", "set", "core.k", "v"][..],
            &["config", "unset", "core.k"][..],
            &["config", "rename-section", "a", "b"][..],
            &["config", "remove-section", "a"][..],
            &["config", "edit"][..],
            &["config", "--get", "--", "core.k", "v"][..],
            &["config", "--default", "-l", "core.k", "v"][..],
            &["config", "core.k", "v"][..],
        ] {
            assert!(!ro_git(bad), "H-04 config must reject {bad:?}");
        }
        for good in [
            &["config", "-l"][..],
            &["config", "--local", "--list"][..],
            &["config", "--get", "user.name"][..],
            &["config", "--get-all", "remote.origin.url"][..],
            &["config", "--get-regexp", "^remote\\."][..],
            &["config", "--get-urlmatch", "http.sslVerify", "https://x"][..],
            &["config", "list"][..],
            &["config", "get", "user.name"][..],
            &["config", "--local", "--get", "--", "user.name"][..],
        ] {
            assert!(ro_git(good), "H-04 config must allow {good:?}");
        }

        // git grep `-O` / `--open-files-in-pager` (and abbreviations) must return false.
        for bad in [
            &["grep", "-O", "echo PWN", "foo"][..],
            &["grep", "-Oecho PWN", "foo"][..],
            &["grep", "-nOecho", "foo"][..],
            &["grep", "--open-files-in-pager", "foo"][..],
            &["grep", "--open-files-in-pager=sh", "foo"][..],
            &["grep", "--open=sh", "foo"][..],
            &["grep", "-e", "--", "-Oecho", "foo"][..],
        ] {
            assert!(!ro_git(bad), "H-04 grep must reject {bad:?}");
        }
        for good in [
            &["grep", "base"][..],
            &["grep", "-n", "-e", "foo", "--", "-O"][..],
            &["grep", "--or", "-e", "a", "-e", "b"][..],
            &["grep", "-eO", "Cargo.toml"][..],
        ] {
            assert!(ro_git(good), "H-04 grep must allow {good:?}");
        }

        // git reflog allowlist: only bare, show, list, exists.
        for bad in [
            &["reflog", "drop"][..],
            &["reflog", "expire", "--all"][..],
            &["reflog", "delete", "HEAD@{1}"][..],
            &["reflog", "write"][..],
        ] {
            assert!(!ro_git(bad), "H-04 reflog must reject {bad:?}");
        }
        for good in [
            &["reflog"][..],
            &["reflog", "show", "--format=%H", "HEAD"][..],
            &["reflog", "list"][..],
            &["reflog", "exists", "HEAD"][..],
        ] {
            assert!(ro_git(good), "H-04 reflog must allow {good:?}");
        }
    }
}
