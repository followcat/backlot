//! Hybrid auto-allow classifier for verified, writable `pi` task actors.
//!
//! Invoked only after all fail-closed hard-deny guards (`guard_shell`,
//! shell-syntax lexing, pinned cargo checks, and `hook_pi_deny`) have already
//! accepted the command. Routine work inside the actor's worktree and role
//! scratch/tmp directories proceeds without prompting, while network utilities,
//! environment dumps/probes, programs whose proof is incomplete, and writes or
//! explicit reads escaping the allowed roots continue to fall back to the
//! interactive `ask` prompt. Unknown programs never auto-allow.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::guard_shell_lex::{SegSep, split_shell_segments_checked};
use crate::hook_pi_deny_cmds::unwrap_cmd_index;
use crate::hook_pi_deny_paths::is_env_assign;
use crate::hook_pi_deny_redirs::strip_segment_redirs_raw;
use crate::permit_cmd::deepest_canonical;

#[path = "hook_pi_allow_backlot_read.rs"]
mod backlot_read;
#[path = "hook_pi_allow_git.rs"]
mod gitcheck;
#[path = "hook_pi_allow_input.rs"]
mod input;
#[path = "hook_pi_allow_mutate.rs"]
mod mutate;
#[path = "hook_pi_allow_paths.rs"]
mod paths;
#[path = "hook_pi_allow_progs.rs"]
mod progs;
#[path = "hook_pi_allow_python.rs"]
mod pycheck;
#[path = "hook_pi_allow_read.rs"]
mod readcheck;
#[path = "hook_pi_allow_sed.rs"]
mod sed;
#[path = "hook_pi_allow_sed_script.rs"]
mod sed_script;
#[path = "hook_pi_allow_tar.rs"]
mod tar;

const MAX_DEPTH: usize = 6;

/// Which auto-allow tier a verified studio role belongs to. Read-only, audit
/// and Hollywood roles never reach the classifier.
#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum RoleTier {
    Actor,
    Director,
    ProducerWriter,
}

fn role_tier(role: &str) -> Option<RoleTier> {
    if crate::permit::is_actor(role) {
        return Some(RoleTier::Actor);
    }
    match role {
        "director" => Some(RoleTier::Director),
        "producer" | "writer" => Some(RoleTier::ProducerWriter),
        _ => None,
    }
}

pub(super) struct AllowCtx<'a> {
    pub(super) write_roots: Vec<PathBuf>,
    pub(super) read_roots: Vec<PathBuf>,
    pub(super) role_dir: Option<&'a Path>,
    pub(super) home: Option<&'a Path>,
    pub(super) tier: RoleTier,
    /// The command line never reassigns or unsets `ROLE_SCRATCH_DIR` /
    /// `TMPDIR`, so their expansion names the same paths the shell will use.
    pub(super) role_vars_stable: bool,
    /// Exact `--with` package specs explicitly declared in the studio's
    /// `[[checks]]` (`uv run --with <spec> ...`), allowed for actor/director.
    pub(super) declared_uv_with: BTreeSet<String>,
}

pub(super) struct SegmentIo<'a> {
    pub(super) here_strings: &'a [String],
    pub(super) heredocs: &'a [CodeBody<'a>],
    pub(super) piped_stdin: bool,
    pub(super) stdin_file: bool,
}

/// A heredoc body carried with its delimiter's quoting, because only a quoted
/// delimiter guarantees the literal text executes without shell expansion.
#[derive(Copy, Clone)]
pub(super) struct CodeBody<'a> {
    pub(super) body: &'a str,
    pub(super) quoted: bool,
}

impl SegmentIo<'_> {
    /// Bodies the shell or interpreter may treat as executable code.
    pub(super) fn code_bodies(&self) -> impl Iterator<Item = &str> {
        self.here_strings
            .iter()
            .map(String::as_str)
            .chain(self.heredocs.iter().map(|h| h.body))
    }

    /// Unquoted heredocs expand `\` and variables before execution, so the
    /// proof must refuse them instead of trusting the raw token scan.
    pub(super) fn heredocs_are_quoted(&self) -> bool {
        self.heredocs.iter().all(|h| h.quoted)
    }
}

/// Return `true` when `cmd` may proceed without an interactive confirmation
/// prompt for a verified, writable `actor-*` role (hub or machine) running
/// inside `work_area`.
#[cfg(test)]
pub(super) fn should_auto_allow_actor_cmd(
    cmd: &str,
    eff_cwd: &Path,
    work_area: &Path,
    role_dir: Option<&Path>,
    read_roots_raw: &[PathBuf],
    home: Option<&Path>,
) -> bool {
    should_auto_allow_tiered(
        cmd,
        eff_cwd,
        work_area,
        None,
        RoleTier::Actor,
        role_dir,
        read_roots_raw,
        home,
        &[],
    )
}

/// Production gate for a verified, non-readonly, non-audit studio role.
/// `producer`/`writer` keep the host main repo read-only and may write only
/// their own `roles/<role>/{scratch,tmp}`; `director` may also write its
/// isolated worktree; `actor-*` keep the original worktree rule.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(super) fn should_auto_allow_role_cmd(
    cmd: &str,
    eff_cwd: &Path,
    work_area: &Path,
    repo_root: Option<&Path>,
    role: &str,
    role_dir: Option<&Path>,
    read_roots_raw: &[PathBuf],
    home: Option<&Path>,
) -> bool {
    should_auto_allow_role_cmd_with_checks(
        cmd,
        eff_cwd,
        work_area,
        repo_root,
        role,
        role_dir,
        read_roots_raw,
        home,
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn should_auto_allow_role_cmd_with_checks(
    cmd: &str,
    eff_cwd: &Path,
    work_area: &Path,
    repo_root: Option<&Path>,
    role: &str,
    role_dir: Option<&Path>,
    read_roots_raw: &[PathBuf],
    home: Option<&Path>,
    declared_checks: &[String],
) -> bool {
    let Some(tier) = role_tier(role) else {
        return false;
    };
    should_auto_allow_tiered(
        cmd,
        eff_cwd,
        work_area,
        repo_root,
        tier,
        role_dir,
        read_roots_raw,
        home,
        declared_checks,
    )
}

#[allow(clippy::too_many_arguments)]
fn should_auto_allow_tiered(
    cmd: &str,
    eff_cwd: &Path,
    work_area: &Path,
    repo_root: Option<&Path>,
    tier: RoleTier,
    role_dir: Option<&Path>,
    read_roots_raw: &[PathBuf],
    home: Option<&Path>,
    declared_checks: &[String],
) -> bool {
    let canon_work = deepest_canonical(work_area);
    let canon_cwd = deepest_canonical(eff_cwd);
    if canon_work.parent().is_none() {
        return false;
    }
    let canon_repo = repo_root.map(deepest_canonical);
    let mut write_roots = Vec::new();
    let mut read_roots = Vec::new();
    match tier {
        RoleTier::Actor => {
            if !canon_cwd.starts_with(&canon_work) {
                return false;
            }
            write_roots.push(canon_work.clone());
            read_roots.push(canon_work.clone());
        }
        RoleTier::Director => {
            if canon_repo
                .as_deref()
                .is_some_and(|repo| repo != canon_work.as_path())
            {
                write_roots.push(canon_work.clone());
            }
            read_roots.push(canon_work.clone());
        }
        RoleTier::ProducerWriter => {}
    }
    if let Some(rd) = role_dir {
        for sub in ["tmp", "scratch"] {
            let root = deepest_canonical(&rd.join(sub));
            if root.parent().is_none() {
                continue;
            }
            for roots in [&mut write_roots, &mut read_roots] {
                if !roots.contains(&root) {
                    roots.push(root.clone());
                }
            }
        }
    }
    for raw in read_roots_raw {
        let root = deepest_canonical(raw);
        if root.parent().is_some() && !read_roots.contains(&root) {
            read_roots.push(root);
        }
    }
    if read_roots.is_empty() {
        return false;
    }
    if tier != RoleTier::Actor && !read_roots.iter().any(|root| canon_cwd.starts_with(root)) {
        return false;
    }
    let ctx = AllowCtx {
        write_roots,
        read_roots,
        role_dir,
        home,
        tier,
        role_vars_stable: crate::hook_pi_deny_paths::role_vars_stable(cmd),
        declared_uv_with: crate::runners::uv_pins::declared_with_specs(declared_checks),
    };
    cmd_safe(cmd, 0, &canon_cwd, false, &ctx)
}

#[allow(clippy::too_many_arguments)]
fn check_segment(
    seg: &[String],
    raw: &[bool],
    subst: &[bool],
    nested: bool,
    compound: bool,
    heredocs: &[CodeBody<'_>],
    piped_stdin: bool,
    depth: usize,
    cwd: &mut PathBuf,
    allow_cd_advance: bool,
    cd_with_other_sep: bool,
    allow_read_cd: bool,
    ctx: &AllowCtx<'_>,
) -> bool {
    let mut seg_cwd = cwd.clone();
    if ctx.tier != RoleTier::Actor && !paths::only_role_expansions(seg) {
        return false;
    }
    if !paths::check_write_redirs(seg, raw, &seg_cwd, ctx) {
        return false;
    }
    let Ok(stdin_file) = paths::check_read_redirs(seg, raw, &seg_cwd, ctx) else {
        return false;
    };
    let Ok((cmd_toks, here_strings)) = strip_segment_redirs_raw(seg, raw) else {
        return false;
    };
    if cmd_toks.is_empty() {
        return true;
    }
    let Ok(idx_opt) = unwrap_cmd_index(&cmd_toks) else {
        return false;
    };
    let Some(idx) = idx_opt else {
        return ctx.tier == RoleTier::Actor && cmd_toks.iter().all(|t| is_env_assign(t));
    };
    let has_tmpdir_assign = cmd_toks[..idx].iter().any(|t| {
        t.split_once('=')
            .is_some_and(|(k, _)| k.strip_suffix('+').unwrap_or(k) == "TMPDIR")
    });
    if ctx.tier != RoleTier::Actor && cmd_toks[..idx].iter().any(|t| is_env_assign(t)) {
        return false;
    }
    if !progs::wrapper_prefix_safe(&cmd_toks[..idx], &mut seg_cwd, ctx) {
        return false;
    }
    let mut active = &cmd_toks[idx..];
    let first = active[0].rsplit('/').next().unwrap_or(active[0].as_str());
    if progs::runner_blocked_for_tier(first, ctx.tier) {
        return false;
    }
    if ctx.tier != RoleTier::Actor
        && progs::is_runner(first)
        && !ctx.write_roots.iter().any(|root| seg_cwd.starts_with(root))
    {
        return false;
    }
    if first == "uv" {
        let Some(rest) = progs::unwrap_uv_run(active, &mut seg_cwd, ctx) else {
            return false;
        };
        if rest.is_empty() {
            return false;
        }
        active = rest;
    }
    let prog = active[0].rsplit('/').next().unwrap_or(active[0].as_str());
    if prog == "backlot"
        && (!backlot_read::plain_invocation(first, idx, active, subst)
            || !heredocs.is_empty()
            || !here_strings.is_empty()
            || nested)
    {
        // The shell expands substitutions and stdin bodies after the guard
        // lexes the line, so a `backlot` segment is provable only as plain
        // words with no substituted word, nested command or stdin body.
        return false;
    }
    let args = &active[1..];
    if prog == "cd" {
        let Some(target) = args.first().map(String::as_str) else {
            return false;
        };
        if args.len() != 1 || target.starts_with('-') {
            return false;
        }
        if ctx.tier != RoleTier::Actor && idx != 0 {
            // A prefix (`!`, `command`, `builtin`) can invert or bypass the
            // `cd` status the `&&` advance relies on, so fixed tiers accept
            // only a plain `cd` as the segment's command.
            return false;
        }
        if ctx.tier != RoleTier::Actor && cd_with_other_sep {
            // A `;`/`||` anywhere in the line may run after a failed `cd`,
            // so fixed tiers cannot keep a proven cwd across it.
            return false;
        }
        let Some(next) = paths::resolve_under(target, &seg_cwd, ctx) else {
            return false;
        };
        let cd_roots = match (ctx.tier, allow_read_cd) {
            (RoleTier::Actor, true) => &ctx.read_roots,
            (RoleTier::Actor, false) => &ctx.write_roots,
            (RoleTier::Director | RoleTier::ProducerWriter, _) => &ctx.read_roots,
        };
        if !cd_roots.iter().any(|r| next.starts_with(r)) {
            return false;
        }
        if allow_cd_advance {
            *cwd = next;
        }
        return true;
    }
    let io = SegmentIo {
        here_strings: &here_strings,
        heredocs,
        piped_stdin,
        stdin_file,
    };
    progs::check_known_program(
        prog,
        args,
        &io,
        depth,
        &seg_cwd,
        compound,
        has_tmpdir_assign,
        ctx,
    )
}

#[cfg(test)]
#[path = "hook_pi_allow_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hook_pi_allow_backlot_tests.rs"]
mod backlot_tests;

fn cmd_safe(
    cmd: &str,
    depth: usize,
    initial_cwd: &Path,
    parent_compound: bool,
    ctx: &AllowCtx<'_>,
) -> bool {
    if depth > MAX_DEPTH || cmd.contains('\0') {
        return false;
    }
    if cmd.trim().is_empty() {
        return true;
    }
    let downgraded;
    let ctx = if ctx.role_vars_stable && !crate::hook_pi_deny_paths::role_vars_stable(cmd) {
        downgraded = AllowCtx {
            write_roots: ctx.write_roots.clone(),
            read_roots: ctx.read_roots.clone(),
            role_dir: ctx.role_dir,
            home: ctx.home,
            tier: ctx.tier,
            role_vars_stable: false,
            declared_uv_with: ctx.declared_uv_with.clone(),
        };
        &downgraded
    } else {
        ctx
    };
    let Ok(preprocessed) = crate::hook_pi_deny_redirs::preprocess_redirs(cmd) else {
        return false;
    };
    let Ok(parsed) = split_shell_segments_checked(&preprocessed) else {
        return false;
    };
    if ctx.tier != RoleTier::Actor && parsed.has_group {
        // Grouping hides whether a `cd` advances the shell's cwd, so fixed
        // tiers fail closed instead of tracking subshell state.
        return false;
    }
    if ctx.tier != RoleTier::Actor && !parsed.nested.is_empty() {
        // A substitution is proven against the initial cwd, but fixed tiers
        // cannot prove the cwd the shell expands it in, so any command
        // substitution, process substitution or backtick asks.
        return false;
    }
    let compound = parent_compound || parsed.segments.len() > 1 || !parsed.nested.is_empty();
    for nest in &parsed.nested {
        if !cmd_safe(nest, depth + 1, initial_cwd, compound, ctx) {
            return false;
        }
    }
    let mut cur_cwd = initial_cwd.to_path_buf();
    let cd_with_other_sep = ctx.tier != RoleTier::Actor && parsed.seps.contains(&SegSep::Other);
    let backlot_chain =
        ctx.tier == RoleTier::Actor && backlot_read::is_read_chain(&parsed, initial_cwd, ctx);
    for (idx, seg) in parsed.segments.iter().enumerate() {
        let seg_heredocs: Vec<CodeBody<'_>> = parsed
            .heredocs
            .iter()
            .filter(|h| h.seg_idx == idx)
            .map(|h| CodeBody {
                body: h.body.as_str(),
                quoted: h.quoted,
            })
            .collect();
        let piped_stdin = idx > 0 && parsed.seps.get(idx - 1) == Some(&SegSep::Pipe);
        let allow_cd_advance = parsed.seps.get(idx) == Some(&SegSep::And);
        if !check_segment(
            seg,
            parsed.raw.get(idx).map(Vec::as_slice).unwrap_or(&[]),
            parsed.subst.get(idx).map(Vec::as_slice).unwrap_or(&[]),
            !parsed.nested.is_empty(),
            compound,
            &seg_heredocs,
            piped_stdin,
            depth,
            &mut cur_cwd,
            allow_cd_advance,
            cd_with_other_sep,
            backlot_chain,
            ctx,
        ) {
            return false;
        }
    }
    true
}
