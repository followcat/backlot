//! Director git proof: read-only subcommands keep the read-root proof; a
//! narrow allowlist of local working-tree/commit subcommands may write only
//! inside the director's write roots. Shared refs, config, remotes, worktrees,
//! history rewrites and outward operations fall back to the prompt.

use std::path::Path;

use super::AllowCtx;
use super::paths::{inside_roots, resolve_under};
use super::progs::{explicit_read_paths, read_program};

const LOCAL_WRITES: &[&str] = &[
    "add",
    "apply",
    "cherry-pick",
    "commit",
    "mv",
    "restore",
    "revert",
    "rm",
    "stash",
];

pub(super) fn check_director_git(args: &[String], cwd: &Path, ctx: &AllowCtx<'_>) -> bool {
    let parsed = crate::guard_git_parse::parse_git_invocation(args);
    if parsed.unknown_global_opt.is_some()
        || !parsed.c_configs.is_empty()
        || !parsed.config_envs.is_empty()
        || parsed.exec_path_override
        || parsed.bare_c_dirs.is_some()
    {
        return false;
    }
    let Some(sub) = parsed.subcmd.as_deref() else {
        return false;
    };
    if read_program("git", args, cwd, ctx) {
        return true;
    }
    if !LOCAL_WRITES.contains(&sub) {
        return false;
    }
    if sub == "stash"
        && parsed
            .sub_args
            .first()
            .is_some_and(|arg| matches!(arg.as_str(), "branch" | "clear"))
    {
        return false;
    }
    let mut effective = cwd.to_path_buf();
    for dir in &parsed.c_dirs {
        let Some(next) = resolve_under(dir, &effective, ctx) else {
            return false;
        };
        if !ctx.write_roots.iter().any(|root| next.starts_with(root)) {
            return false;
        }
        effective = next;
    }
    if !ctx
        .write_roots
        .iter()
        .any(|root| effective.starts_with(root))
    {
        return false;
    }
    for dir in parsed
        .git_dir_flags
        .iter()
        .chain(parsed.work_tree_flags.iter())
    {
        if !inside_roots(dir, &effective, &ctx.write_roots, ctx) {
            return false;
        }
    }
    explicit_read_paths(&parsed.sub_args, &effective, ctx)
}
