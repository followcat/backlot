//! Safe auto-answering of permission prompts already covered by active
//! grants plus the fixed read-only permission set.

use backlot_model::event::{ApprovalDecision, PermitKind};
use backlot_model::permit::{grants_for, role_key};
use std::path::{Path, PathBuf};

use backlot_model::state::StudioState;

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a prompt's visible command is the same command the hook
/// request named. Any mismatch — or a screen that names no command —
/// stops auto-answering.
pub(crate) fn screen_matches(runner: &str, screen: &str, command: &str) -> bool {
    let Some(block) = crate::permit::prompt_block(runner, screen) else {
        return false;
    };
    let block = format!(" {} ", squash(&block));
    let command = format!(" {} ", squash(command));
    block.contains(&command)
}

fn fixed_covers(rule: &str) -> bool {
    crate::permit_cmd::fixed_covers(rule)
}

/// Whether the complete command is provably read-only for this studio
/// role. Guard classification runs first, exactly as grant coverage does.
pub(crate) fn readonly_shell(
    state: &StudioState,
    role: &str,
    dir: &Path,
    command: &str,
    cwd: Option<&Path>,
    env: &crate::cli::Env,
) -> bool {
    let Some(studio) = state.studio.as_ref() else {
        return false;
    };
    let Some(cwd) = cwd else {
        return false;
    };
    let area = crate::workareas::role_dir(dir, &studio.repo, role, studio.no_git);
    if !matches!(
        crate::guard_shell::classify_command_line(command, &studio.push, cwd, env),
        crate::guard_rules::GuardVerdict::Allow
    ) {
        return false;
    }
    let role_dir = dir.join("roles").join(role);
    let roots = crate::readonly_cmd::roots(dir, Path::new(&studio.repo), &role_dir, &area);
    let home = env.get("HOME").map(std::path::PathBuf::from);
    crate::readonly_cmd::check_command(command, cwd, &roots, home.as_deref()).is_ok()
}

/// Whether the prompt is the user's to answer, so the automatic
/// path must leave it alone: the same ownership predicates
/// `raise_permission` flags with `needs_user` (S9b). A non-actor
/// role is always the user's; so is an actor's prompt whose screen
/// or hook command reaches for the role-identity variables, an
/// environment-clearing flag or secret material, and a cursor file
/// picker whose target the stage cannot verify inside the role's
/// work area (S12f). A grant never makes any of them answerable.
pub(crate) fn user_owned(
    role: &str,
    runner: &str,
    screen: &str,
    command: Option<&str>,
    area: &Path,
) -> bool {
    crate::permit::needs_user(role, runner, screen, command)
        || crate::permit::cursor_needs_user(runner, screen, area)
}

/// The active edit grant exactly matching a canonical edit rule.
pub(crate) fn covering_edit_grant(
    state: &StudioState,
    role: &str,
    rule: &str,
) -> Option<Vec<String>> {
    let key = role_key(state, role);
    let grant = grants_for(state, &key)
        .into_iter()
        .find(|g| g.kind == PermitKind::Edit && g.rule == rule)?;
    Some(vec![grant.id.clone()])
}

/// Whether the edit target is visible in the prompt screen. The exact
/// canonical rule or the prompt's original spelling both count; a screen
/// naming neither is never auto-answered.
pub(crate) fn edit_screen_matches(screen: &str, original: &str, rule: &str) -> bool {
    screen.contains(original) || screen.contains(rule)
}

/// Shell coverage against an explicit grant set and guard context — the
/// shared core used by studio roles and Hollywood.
pub(crate) fn covering_shell_grants_in(
    grants: &[&backlot_model::event::PermitRecord],
    command: &str,
    policy: &backlot_model::push_policy::PushPolicy,
    cwd: &Path,
    env: &crate::cli::Env,
) -> Option<Vec<String>> {
    if !matches!(
        crate::guard_shell::classify_command_line(command, policy, cwd, env),
        crate::guard_rules::GuardVerdict::Allow
    ) {
        return None;
    }
    let derived = crate::permit_rules::coverage(command).ok()?;
    let mut used = Vec::new();
    for segment in derived {
        // Step 2's provably read-only classifier owns the fixed shell
        // readers now: their file arguments must stay inside the role's
        // roots. `backlot msg show` and `backlot check-run` are the remaining
        // fixed commands — backlot's own ledger reader and declared-check runner.
        if fixed_covers(&segment.rule)
            && matches!(
                crate::permit_cmd::strip_git_location(&segment.rule).as_str(),
                "backlot msg show" | "backlot check-run"
            )
        {
            continue;
        }
        let grant = grants.iter().find(|g| {
            g.kind == PermitKind::Shell
                && (g.rule == segment.rule
                    || g.rule == crate::permit_cmd::strip_git_location(&segment.rule))
        })?;
        if !used.iter().any(|id| id == &grant.id) {
            used.push(grant.id.clone());
        }
    }
    Some(used)
}

#[cfg_attr(not(test), allow(dead_code))]
fn shell_quote_token(tok: &str) -> String {
    if !tok.is_empty()
        && tok.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | '-' | '.' | '/' | ':' | '=' | '+' | '@' | ',' | '%')
        })
    {
        return tok.to_string();
    }
    format!("'{}'", tok.replace('\'', "'\\''"))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn join_segment_shell(segment: &[String]) -> String {
    segment
        .iter()
        .map(|tok| shell_quote_token(tok))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg_attr(not(test), allow(dead_code))]
struct PinnedRoleCtx<'a> {
    role: &'a str,
    readonly: bool,
    is_audit: bool,
    work_area: Option<&'a Path>,
    check_decls: &'a [backlot_model::event::CheckDecl],
    cwd: &'a Path,
    home: Option<&'a Path>,
}

#[cfg_attr(not(test), allow(dead_code))]
fn segment_pinned_cargo_allows(
    seg_line: &str,
    ctx: &PinnedRoleCtx<'_>,
    env: &crate::cli::Env,
) -> bool {
    if ctx.readonly
        || ctx.is_audit
        || !crate::permit::is_actor(ctx.role)
        || ctx.check_decls.is_empty()
    {
        return false;
    }
    let Some(area) = ctx.work_area else {
        return false;
    };
    if !crate::runners::cargo_pins::inside_work_area(ctx.cwd, area) {
        return false;
    }
    let Some(home_str) = ctx.home.and_then(Path::to_str) else {
        return false;
    };
    crate::runners::cargo_pins::is_pinned_command(seg_line, ctx.check_decls, home_str)
        || crate::runners::cargo_pins::is_plain_pinned_command(
            seg_line,
            ctx.check_decls,
            home_str,
            env.get("RUSTUP_TOOLCHAIN"),
            env.get("CARGO_TARGET_DIR"),
            env.get("PATH"),
        )
}

#[cfg_attr(not(test), allow(dead_code))]
fn is_small_fd_prefix(p: &str) -> bool {
    matches!(p, "" | "0" | "1" | "2")
}

#[cfg_attr(not(test), allow(dead_code))]
fn strip_compound_benign_redirs(segment: &[String]) -> Option<Vec<String>> {
    let mut cmd = Vec::with_capacity(segment.len());
    let mut i = 0usize;
    while i < segment.len() {
        let w = segment[i].as_str();
        if !w.contains('<') && !w.contains('>') {
            cmd.push(segment[i].clone());
            i += 1;
            continue;
        }
        let digits = w.len() - w.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (fd, op) = (&w[..digits], &w[digits..]);
        if !is_small_fd_prefix(fd) || op.is_empty() {
            return None;
        }
        if let Some(target) = op.strip_prefix(">&").or_else(|| op.strip_prefix("<&")) {
            if matches!(target, "-" | "0" | "1" | "2") {
                i += 1;
                continue;
            }
            return None;
        }
        if matches!(op, ">" | ">>" | "<") {
            if segment.get(i + 1).map(String::as_str) == Some("/dev/null") {
                i += 2;
                continue;
            }
            return None;
        }
        if matches!(op, ">/dev/null" | ">>/dev/null" | "</dev/null") {
            i += 1;
            continue;
        }
        return None;
    }
    Some(cmd)
}

#[cfg_attr(not(test), allow(dead_code))]
fn segment_changes_cwd(cmd: &[String]) -> bool {
    let mut i = 0usize;
    while i < cmd.len() {
        let rest = &cmd[i..];
        match crate::guard_shell::unwrap_command(rest, true, true) {
            Ok(crate::guard_shell::Unwrapped::Program(n)) => {
                if rest[..n].iter().any(|t| {
                    matches!(t.as_str(), "-C" | "--chdir")
                        || t.starts_with("--chdir=")
                        || (t.starts_with("-C") && t.len() > 2)
                }) {
                    return true;
                }
                i += n;
            }
            Ok(crate::guard_shell::Unwrapped::NonExecuting) => return false,
            Err(_) => return true,
        }
        let Some(tok) = cmd.get(i) else {
            return false;
        };
        let base = tok.rsplit('/').next().unwrap_or(tok);
        if base == "builtin" {
            i += 1;
            if cmd.get(i).map(String::as_str) == Some("--") {
                i += 1;
            }
            continue;
        }
        return matches!(base, "cd" | "pushd" | "popd");
    }
    false
}

/// Shell coverage for compound commands (`&&`, `;`, pipelines) across explicit
/// read-only roots, studio-pinned cargo, and active shell grants. Callers must
/// run `classify_line_for_hook` with `GitContext` first. Returns `Some(ids)`
/// only when every segment passes and at least one grant ID is consumed.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn covering_compound_shell_grants_in(
    grants: &[&backlot_model::event::PermitRecord],
    command: &str,
    role: &str,
    readonly: bool,
    is_audit: bool,
    work_area: Option<&Path>,
    declared_checks: &[String],
    policy: &backlot_model::push_policy::PushPolicy,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
    env: &crate::cli::Env,
) -> Option<Vec<String>> {
    let parsed = crate::guard_shell_lex::split_shell_segments_checked(command).ok()?;
    if parsed.backgrounded
        || !parsed.nested.is_empty()
        || !parsed.heredocs.is_empty()
        || parsed.segments.is_empty()
    {
        return None;
    }
    let cwd_in_roots = crate::readonly_path::check_cwd(cwd, roots).is_ok();
    let check_decls: Vec<backlot_model::event::CheckDecl> = declared_checks
        .iter()
        .map(|run| backlot_model::event::CheckDecl::new("", run, 0))
        .collect();
    let pinned_ctx = PinnedRoleCtx {
        role,
        readonly,
        is_audit,
        work_area,
        check_decls: &check_decls,
        cwd,
        home,
    };
    let mut used = Vec::new();
    for segment in &parsed.segments {
        let stripped = strip_compound_benign_redirs(segment)?;
        if segment_changes_cwd(&stripped) {
            return None;
        }
        if cwd_in_roots && crate::readonly_cmd::check_segment(segment, cwd, roots, home).is_ok() {
            continue;
        }
        let seg_line = join_segment_shell(segment);
        if segment_pinned_cargo_allows(&seg_line, &pinned_ctx, env) {
            continue;
        }
        let seg_ids = covering_shell_grants_in(grants, &seg_line, policy, cwd, env)?;
        for id in seg_ids {
            if !used.iter().any(|existing| existing == &id) {
                used.push(id);
            }
        }
    }
    (!used.is_empty()).then_some(used)
}

/// The active grant ids covering every segment of `command`, or `None`
/// when the command is once-only, partly uncovered, or a guard would
/// not plainly allow it. Fixed read-only rules need no grant id.
pub(crate) fn covering_shell_grants(
    state: &StudioState,
    role: &str,
    command: &str,
    env: &crate::cli::Env,
) -> Option<Vec<String>> {
    let studio = state.studio.as_ref()?;
    let key = role_key(state, role);
    let grants = grants_for(state, &key);
    covering_shell_grants_in(
        &grants,
        command,
        &studio.push,
        std::path::Path::new(&studio.repo),
        env,
    )
}

/// The runner allow key for an auto-answer, through the same caps table
/// a recorded decision uses.
pub(crate) fn allow_key(runner: &str) -> Option<&'static str> {
    crate::permit::approval_keys(runner, ApprovalDecision::Allow)
}
