//! Safe auto-answering of permission prompts already covered by active
//! grants plus the fixed read-only permission set.

use backlot_model::event::{ApprovalDecision, PermitKind};
use backlot_model::permit::{grants_for, role_key};
use std::path::{Path, PathBuf};

use backlot_model::state::StudioState;

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_dashed_rule(line: &str) -> bool {
    let t = line.trim();
    t.chars().count() >= 4 && t.chars().all(|c| c == '╌')
}

/// Extract the exact command text shown inside a runner's live prompt block.
fn prompt_command(runner: &str, screen: &str) -> Option<String> {
    match runner {
        "pi" | "omp" | "cmd" => crate::runners::prompt_detail(runner, screen),
        "claude" => {
            let lines: Vec<&str> = screen.lines().collect();
            let ask = lines
                .iter()
                .rposition(|l| l.trim_start().starts_with("❯ 1."))?;
            let start = lines[..ask]
                .iter()
                .rposition(|l| crate::runners::work::is_full_width_rule(l))?;
            let body = &lines[start + 1..ask];
            let stop = body
                .iter()
                .position(|l| l.contains("Do you want to proceed?"))
                .unwrap_or(body.len());
            let head = &body[..stop];
            let first_dash = head.iter().position(|l| is_dashed_rule(l))?;
            let rel_second = head[first_dash + 1..]
                .iter()
                .position(|l| is_dashed_rule(l))?;
            let cmd = squash(&head[first_dash + 1..first_dash + 1 + rel_second].join("\n"));
            (!cmd.is_empty()).then_some(cmd)
        }
        "cursor" => {
            let lines: Vec<&str> = screen.lines().collect();
            let ask = lines
                .iter()
                .rposition(|l| l.trim_start().starts_with("→ "))?;
            let start = lines[..ask]
                .iter()
                .rposition(|l| crate::runners::work::is_full_width_rule(l))?;
            let q = lines[start + 1..ask]
                .iter()
                .rposition(|l| l.trim() == "Run this command?")?;
            let body = &lines[start + 1..start + 1 + q];
            let cmd_start = body.iter().position(|l| l.trim_start().starts_with('$'))?;
            let mut joined = body[cmd_start..]
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            joined = joined.strip_prefix('$')?.trim().to_string();
            // Cursor appends ` in <dir>` to the displayed command line.
            if let Some((cmd, dir)) = joined.rsplit_once(" in ")
                && !dir.contains(' ')
            {
                joined = cmd.trim().to_string();
            }
            (!joined.is_empty()).then_some(squash(&joined))
        }
        "devin" => {
            let lines: Vec<&str> = screen.lines().collect();
            let ask = crate::runners::prompt::phrase_line(&lines, "Approval required")?;
            let start = lines[..ask]
                .iter()
                .rposition(|l| l.trim_start().starts_with('●'))?;
            let body = &lines[start + 1..ask];
            let cmd_lines: Vec<&str> = body
                .iter()
                .map(|l| l.trim().trim_start_matches('│').trim())
                .filter(|l| !l.is_empty())
                .collect();
            let mut joined = cmd_lines.join(" ");
            joined = joined.strip_prefix('$')?.trim().to_string();
            (!joined.is_empty()).then_some(squash(&joined))
        }
        "fake" => {
            let lines: Vec<&str> = screen.lines().collect();
            let start = lines
                .iter()
                .rposition(|l| l.trim_end() == "fake-work: blocked")?;
            let rest = &lines[start + 1..];
            let cmd = rest
                .iter()
                .find_map(|l| l.trim().strip_prefix("fake-prompt:"))?
                .trim();
            (!cmd.is_empty()).then_some(squash(cmd))
        }
        "cline" => {
            let lines: Vec<&str> = screen.lines().collect();
            let start = crate::runners::prompt::phrase_line(&lines, "Cline needs permission")?;
            let end = lines[start..]
                .iter()
                .position(|l| l.trim_start().starts_with("[y]"))
                .map_or(lines.len(), |i| start + i);
            let body = &lines[start + 1..end];
            let cmd_start = body.iter().position(|l| l.trim_start().starts_with("$ "))?;
            let joined = body[cmd_start..]
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let cmd = joined.strip_prefix('$')?.trim();
            (!cmd.is_empty()).then_some(squash(cmd))
        }
        "codex" => {
            let detail = crate::runners::prompt_detail("codex", screen)?;
            let (_, after) = detail.split_once('`')?;
            let (cmd, _) = after.rsplit_once('`')?;
            let cmd = squash(cmd);
            (!cmd.is_empty()).then_some(cmd)
        }
        "agy" => {
            let lines: Vec<&str> = screen.lines().collect();
            let start = crate::runners::prompt::phrase_line(&lines, "Requesting permission for:")?;
            let end = lines[start + 1..]
                .iter()
                .position(|l| {
                    let t = l.trim_start();
                    t.starts_with("1.")
                        || t.starts_with("> 1.")
                        || t.starts_with("❯ 1.")
                        || t == "Run this command?"
                })
                .map_or(lines.len(), |i| start + 1 + i);
            let cmd = squash(&lines[start + 1..end].join("\n"));
            (!cmd.is_empty()).then_some(cmd)
        }
        _ => None,
    }
}

/// Whether a prompt's visible command is the same command the hook
/// request named. Uses structured command extraction inside the active
/// prompt block so a compound command (`cargo test && rm -rf ~`) or
/// prior scrollback can never match a shorter prefix command.
pub(crate) fn screen_matches(runner: &str, screen: &str, command: &str) -> bool {
    if crate::permit::prompt_block(runner, screen).is_none() {
        return false;
    }
    let want = squash(command);
    if want.is_empty() {
        return false;
    }
    prompt_command(runner, screen).is_some_and(|shown| squash(&shown) == want)
}

/// Build a full [`crate::guard::StudioGuardInfo`] for `role` from reduced studio
/// state so `permit_auto` and `permit_cmd` enforce `work_area`, `readonly`,
/// `audit_tasks`, `pending_supervision_tasks`, `permit_roots`, and `readonly_roots`
/// identically to the live guard.
pub(crate) fn role_guard_info(
    state: &StudioState,
    role: &str,
    studio_dir: Option<&Path>,
    env: &crate::cli::Env,
) -> Option<crate::guard::StudioGuardInfo> {
    let studio = state.studio.as_ref()?;
    let resolved_dir: Option<PathBuf> = studio_dir
        .map(Path::to_path_buf)
        .or_else(|| studio.worker_dir.as_deref().map(PathBuf::from))
        .or_else(|| {
            let name = env
                .get("BACKLOT_STUDIO")
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let candidate = crate::store::studio_dir(&crate::store::root_dir(&env.vars), name);
            candidate
                .join("events.jsonl")
                .is_file()
                .then_some(candidate)
        });
    let repo_root = PathBuf::from(&studio.repo);
    let work_area = resolved_dir
        .as_deref()
        .map(|dir| crate::workareas::role_dir(dir, &studio.repo, role, studio.no_git))
        .unwrap_or_else(|| repo_root.clone());
    let role_dir = resolved_dir
        .as_deref()
        .map(|dir| dir.join("roles").join(role));
    let audit_tasks: std::collections::BTreeSet<String> = state
        .tasks
        .values()
        .filter(|t| t.is_readonly_or_audit())
        .map(|t| t.id.clone())
        .collect();
    let pending_supervision_tasks: std::collections::BTreeSet<String> = state
        .tasks
        .values()
        .filter(|t| t.status == backlot_model::TaskStatus::PendingSupervision)
        .map(|t| t.id.clone())
        .collect();
    let raw_actor = state.role_actor(role);
    let is_audit = backlot_model::state::actor_task(role).is_some_and(|t| audit_tasks.contains(t));
    let readonly = is_audit
        || raw_actor
            .as_ref()
            .is_some_and(|a| a.permission_profile == "readonly");
    let actor = (role != backlot_model::hollywood::HOLLYWOOD)
        .then_some(raw_actor)
        .flatten();
    let role_verified = actor.is_some();
    let key = role_key(state, role);
    let grants = grants_for(state, &key);
    let permit_roots = grants
        .iter()
        .filter(|p| p.kind == PermitKind::Path)
        .map(|p| PathBuf::from(&p.rule))
        .collect();
    let readonly_roots =
        crate::guard::sanitize_readonly_roots(&studio.readonly_roots, resolved_dir.as_deref(), env);
    let mut protected_set: std::collections::BTreeSet<String> =
        studio.protected_paths.iter().cloned().collect();
    for t in state.tasks.values() {
        if !t.status.is_terminal() {
            protected_set.extend(t.protect_paths.iter().cloned());
        }
    }
    let protected_paths: Vec<String> = protected_set.into_iter().collect();
    let remote_role_key = backlot_model::permit::resolve_role_key(state, role);
    let remote_hosts = remote_role_key
        .as_deref()
        .filter(|k| *k != "hollywood")
        .map(|k| backlot_model::permit::remote_hosts_for(state, k))
        .unwrap_or_default();
    Some(crate::guard::StudioGuardInfo {
        policy: studio.push.clone(),
        role_dir,
        work_area: Some(work_area),
        repo_root: Some(repo_root),
        members: studio.members.clone(),
        readonly,
        studio: resolved_dir
            .as_deref()
            .and_then(|d| d.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string),
        audit_tasks,
        pending_supervision_tasks,
        permit_roots,
        readonly_roots,
        protected_paths,
        verify_auto_allow: studio.verify_auto_allow,
        snapshot_error: None,
        remote_role_key,
        remote_hosts,
        remote_declined: std::collections::BTreeSet::new(),
        shell_permits: Vec::new(),
        declared_checks: Vec::new(),
        runner: actor.map(|a| a.runner),
        role: role_verified.then(|| role.to_string()),
        is_audit,
        role_verified,
    })
}

fn fixed_covers(rule: &str) -> bool {
    crate::permit_cmd::fixed_covers(rule)
}

/// Whether the complete command is provably read-only for this studio
/// role. Guard classification runs first with the role's full context,
/// exactly as grant coverage does.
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
    let Some(info) = role_guard_info(state, role, Some(dir), env) else {
        return false;
    };
    let area = info
        .work_area
        .clone()
        .unwrap_or_else(|| crate::workareas::role_dir(dir, &studio.repo, role, studio.no_git));
    let ctx = crate::guard_git::GitContext::from_info(&info, &info.policy, cwd, env);
    if !matches!(
        crate::guard_shell::classify_command_line_with_ctx(command, &ctx).verdict,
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

fn is_path_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\' | '~')
}

/// Match `needle` inside `haystack` on strict path boundaries so `/work/a`
/// never matches `/work/a.env` or `/work/ab` and `a.rs` never matches
/// `/etc/a.rs`.
fn path_bounded_contains(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let end = idx + needle.len();
        let prev = haystack[..idx].chars().next_back();
        let next = haystack[end..].chars().next();
        let left_ok = prev.is_none_or(|c| !is_path_word_char(c) && c != '.');
        let right_ok = match next {
            None => true,
            Some('.') => haystack[end + 1..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '`' | '?')),
            Some(c) => !is_path_word_char(c),
        };
        if left_ok && right_ok {
            return true;
        }
        start = idx + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Isolate the active prompt region from `screen` for edit-target verification,
/// dropping prior scrollback above the live divider rule and diff body lines.
fn active_edit_region(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().collect();
    let region_lines: Vec<&str> = if let Some(rule) = lines
        .iter()
        .rposition(|l| crate::runners::work::is_full_width_rule(l))
    {
        lines[rule + 1..].to_vec()
    } else if let Some(block) = [
        "claude", "cursor", "cmd", "codex", "devin", "cline", "agy", "omp", "pi", "fake",
    ]
    .into_iter()
    .find_map(|r| crate::permit::prompt_block(r, screen))
    {
        return block;
    } else {
        lines
    };
    region_lines
        .into_iter()
        .filter(|l| {
            let t = l.trim_start();
            !t.starts_with("+ ") && !t.starts_with("- ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Extract the live file target from a Cursor approval picker, scanning only
/// the `in <path>` line immediately above `→` and `Add <Verb>(<path>) to
/// allowlist` options strictly below `→` (never diff preview lines).
fn cursor_live_file_target(screen: &str) -> Option<&str> {
    let lines: Vec<&str> = screen.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| crate::runners::work::is_full_width_rule(l))
        .map_or(0, |i| i + 1);
    let region = &lines[start..];
    let cur = region
        .iter()
        .rposition(|l| l.trim_start().starts_with("→ "))?;
    const FILE_QS: &[&str] = &[
        "Write to this file?",
        "Write this file?",
        "Read this file?",
        "Delete this file?",
        "Proceed with this edit?",
    ];
    let q = region[..cur]
        .iter()
        .rposition(|l| FILE_QS.contains(&l.trim()))?;
    if cur - q > 4 {
        return None;
    }
    let mut in_path: Option<&str> = None;
    for l in &region[q + 1..cur] {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        let p = t.strip_prefix("in ")?;
        if in_path.is_some() {
            return None;
        }
        in_path = Some(p);
    }
    let mut add_path: Option<&str> = None;
    for l in &region[cur + 1..] {
        let t = l.trim();
        if t.is_empty() || crate::runners::work::is_full_width_rule(l) || t.starts_with("←/→") {
            break;
        }
        let Some(rest) = t.strip_prefix("Add ") else {
            continue;
        };
        let Some(open) = rest.find('(') else {
            continue;
        };
        if !matches!(&rest[..open], "Write" | "Read" | "Delete" | "Edit" | "File") {
            continue;
        }
        let after = &rest[open + 1..];
        let Some(close) = after.rfind(") to allowlist") else {
            continue;
        };
        let tail = &after[close + ") to allowlist".len()..];
        if !matches!(tail, "" | "?" | "? (tab)" | " (tab)") {
            continue;
        }
        if add_path.is_some() {
            return None;
        }
        add_path = Some(&after[..close]);
    }
    let truncated = |p: &str| p.is_empty() || p.contains("...") || p.contains('…');
    match (add_path, in_path) {
        (Some(a), Some(i)) if !truncated(a) => {
            if truncated(i) {
                let suffix = i.trim_start_matches("...").trim_start_matches('…');
                (!suffix.is_empty() && a.ends_with(suffix)).then_some(a)
            } else {
                (a == i).then_some(a)
            }
        }
        (Some(a), None) if !truncated(a) => Some(a),
        (None, Some(i)) if !truncated(i) => Some(i),
        _ => None,
    }
}

/// Whether the edit target is visible in the active prompt block (never
/// prior scrollback or diff preview lines, and matched on strict path
/// boundaries).
pub(crate) fn edit_screen_matches(screen: &str, original: &str, rule: &str) -> bool {
    if original.is_empty() && rule.is_empty() {
        return false;
    }
    if crate::runners::work::cursor_approval_picker(screen) {
        return cursor_live_file_target(screen).is_some_and(|target| {
            (!original.is_empty() && target == original) || (!rule.is_empty() && target == rule)
        });
    }
    let region = active_edit_region(screen);
    path_bounded_contains(&region, original) || path_bounded_contains(&region, rule)
}

fn covering_shell_grants_with_ctx(
    grants: &[&backlot_model::event::PermitRecord],
    command: &str,
    ctx: &crate::guard_git::GitContext<'_>,
) -> Option<Vec<String>> {
    if !matches!(
        crate::guard_shell::classify_command_line_with_ctx(command, ctx).verdict,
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
                && !g.is_exhausted()
                && (g.rule == segment.rule
                    || g.rule == crate::permit_cmd::strip_git_location(&segment.rule))
        })?;
        if !used.iter().any(|id| id == &grant.id) {
            used.push(grant.id.clone());
        }
    }
    Some(used)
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
    let ctx = crate::guard_git::GitContext::bare(policy, cwd, env);
    covering_shell_grants_with_ctx(grants, command, &ctx)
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
        || parsed.has_group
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
        let mut seg_ctx = crate::guard_git::GitContext::bare(policy, cwd, env);
        seg_ctx.work_area = work_area;
        seg_ctx.readonly = readonly || is_audit;
        let seg_ids = covering_shell_grants_with_ctx(grants, &seg_line, &seg_ctx)?;
        for id in seg_ids {
            if !used.iter().any(|existing| existing == &id) {
                used.push(id);
            }
        }
    }
    (!used.is_empty()).then_some(used)
}

/// Enforce usage limits, live-evidence readiness (`evidence_run`), and
/// fix-gated retry (`retry_after_fix`) before allowing a matched permit set.
pub(crate) fn check_permit_gates(
    dir: &Path,
    state: &StudioState,
    role: &str,
    grant_ids: &[String],
    work_area_override: Option<&Path>,
) -> Result<(), String> {
    let Some(cfg) = state.studio.as_ref() else {
        return Err("no studio recorded yet".into());
    };
    for id in grant_ids {
        let Some(permit) = state.permits.get(id) else {
            return Err(format!("permit '{id}' is no longer active"));
        };
        if permit.is_exhausted() {
            return Err(format!(
                "permit '{id}' exhausted ({}/{} uses consumed)",
                permit.uses_consumed,
                permit.max_uses.unwrap_or(0)
            ));
        }
        if permit.evidence_run {
            let task_id = backlot_model::state::actor_task(role)
                .ok_or_else(|| format!("evidence permit '{id}' requires an actor task role"))?;
            crate::evidence::check_ready_for_evidence(dir, state, task_id, role, true)
                .map_err(|e| e.message().to_string())?;
        }
        if permit.retry_after_fix && permit.uses_consumed >= 1 {
            let task_id = backlot_model::state::actor_task(role).ok_or_else(|| {
                format!("retry-after-fix permit '{id}' requires an actor task role")
            })?;
            let task = state
                .tasks
                .get(task_id)
                .ok_or_else(|| format!("unknown task '{task_id}' for permit '{id}'"))?;
            let Some(prev) = state.latest_evidence_run_for_permit(&permit.id) else {
                return Err(format!(
                    "retry-after-fix permit '{id}' requires recording attempt 1 first (`backlot evidence record --task {task_id} --run-id <id> --permit {id} --outcome harness_fault`)"
                ));
            };
            if prev.outcome != backlot_model::event::EvidenceOutcome::HarnessFault {
                return Err(format!(
                    "retry-after-fix permit '{id}' refuses retry after attempt 1 outcome '{}' (only 'harness_fault' may retry)",
                    prev.outcome
                ));
            }
            let req_v = task.requirement_version;
            if let Some(budget) = cfg.evidence_budget_per_req {
                let used = state.evidence_runs_used(req_v);
                if used >= budget {
                    crate::evidence::raise_budget_exhausted_attention(
                        dir, role, req_v, used, budget,
                    );
                    return Err(format!(
                        "evidence budget exhausted for req v{req_v} ({used}/{budget} live evidence runs used)"
                    ));
                }
            }
            if !cfg.no_git {
                let wt = work_area_override
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| {
                        crate::workareas::role_dir(dir, &cfg.repo, role, cfg.no_git)
                    });
                let (clean, head) = crate::evidence::worktree_clean_head(&wt)
                    .map_err(|e| e.message().to_string())?;
                if !clean {
                    return Err(format!(
                        "retry-after-fix permit '{id}' requires a clean worktree with a committed fix"
                    ));
                }
                if head == prev.head_commit {
                    let short = &head[..head.len().min(12)];
                    return Err(format!(
                        "retry-after-fix permit '{id}' requires a new fix commit (HEAD is still {short})"
                    ));
                }
                if let Some(check_name) = task.preflight_check.as_deref()
                    && !state.has_preflight_for_head(task_id, check_name, &head)
                {
                    let short = &head[..head.len().min(12)];
                    return Err(format!(
                        "retry-after-fix permit '{id}' requires clean preflight '{check_name}' on fix commit {short}; run `backlot check-run {check_name}` first"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// The active grant ids covering every segment of `command`, or `None`
/// when the command is once-only, partly uncovered, or a guard would
/// not plainly allow it under the role's full `GitContext`. Fixed
/// read-only rules need no grant id.
pub(crate) fn covering_shell_grants(
    state: &StudioState,
    role: &str,
    command: &str,
    env: &crate::cli::Env,
) -> Option<Vec<String>> {
    let info = role_guard_info(state, role, None, env)?;
    let cwd = info.work_area.as_deref().or(info.repo_root.as_deref())?;
    let ctx = crate::guard_git::GitContext::from_info(&info, &info.policy, cwd, env);
    let key = role_key(state, role);
    let grants = grants_for(state, &key);
    covering_shell_grants_with_ctx(&grants, command, &ctx)
}

/// The runner allow key for an auto-answer, through the same caps table
/// a recorded decision uses.
pub(crate) fn allow_key(runner: &str) -> Option<&'static str> {
    crate::permit::approval_keys(runner, ApprovalDecision::Allow)
}
