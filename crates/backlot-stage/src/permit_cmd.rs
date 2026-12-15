//! CLI implementation of remembered permission grants: scoped approve,
//! `permit list` and `permit revoke`.

use std::path::{Path, PathBuf};

use backlot_model::event::{
    ApprovalDecision, EventKind, PERMISSION_PROMPT, PermitKind, PermitScope,
};
use backlot_model::permit::role_key;
use backlot_model::state::StudioState;
use backlot_model::{EventBy, NewEvent};

use crate::args::{ApprovalScope, Common, PermitCmd};
use crate::cli::{Env, Fail};
use crate::store::{self, Pending};

fn pending(kind: EventKind, by: &EventBy) -> Pending {
    Pending {
        event: NewEvent::new(by.clone(), kind),
        files: Vec::new(),
    }
}

/// What the prompt asks for. A hook signal distinguishes the two native
/// kinds; without one only a shell command can be remembered safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Shell(String),
    Edit(String),
}

pub(crate) fn target_from_tool_input(input: &serde_json::Value) -> Option<Target> {
    if let Some(command) = input.get("command").and_then(|v| v.as_str()) {
        return Some(Target::Shell(command.to_string()));
    }
    input
        .get("file_path")
        .and_then(|v| v.as_str())
        .map(|p| Target::Edit(p.to_string()))
}

fn target_from_signal(dir: &Path, seq: u64) -> Option<Target> {
    let text = std::fs::read_to_string(dir.join("attention").join(format!("{seq}.signal"))).ok()?;
    let s: crate::signals::Signal = serde_json::from_str(&text).ok()?;
    target_from_tool_input(s.tool_input.as_ref()?)
}

fn target(dir: &Path, runner: &str, seq: u64) -> Option<Target> {
    if let Some(t) = target_from_signal(dir, seq) {
        return Some(t);
    }
    let screen = std::fs::read_to_string(dir.join("attention").join(format!("{seq}.txt"))).ok()?;
    crate::runners::prompt_detail(runner, &screen).map(Target::Shell)
}

fn guard_allows(command: &str, state: &StudioState, env: &Env, dir: &Path, person: &str) -> bool {
    let Some(info) = crate::permit_auto::role_guard_info(state, person, Some(dir), env) else {
        return false;
    };
    let cwd = info
        .work_area
        .as_deref()
        .or(info.repo_root.as_deref())
        .unwrap_or(dir);
    let ctx = crate::guard_git::GitContext::from_info(&info, &info.policy, cwd, env);
    matches!(
        crate::guard_shell::classify_command_line_with_ctx(command, &ctx).verdict,
        crate::guard_rules::GuardVerdict::Allow
    )
}

pub(crate) fn strip_git_location(rule: &str) -> String {
    let words: Vec<&str> = rule.split_whitespace().collect();
    if words.first() != Some(&"git") {
        return rule.to_string();
    }
    let mut out = vec!["git".to_string()];
    let mut i = 1;
    while i < words.len() {
        match words[i] {
            "-C" | "--git-dir" | "--work-tree" => i += 2,
            w if w.starts_with("--git-dir=") || w.starts_with("--work-tree=") => i += 1,
            w => {
                out.push(w.to_string());
                i += 1;
            }
        }
    }
    out.join(" ")
}

fn fixed_shell_rules() -> impl Iterator<Item = &'static str> {
    crate::runners::READ_ONLY
        .iter()
        .copied()
        .chain(crate::runners::WORKTREE_DIAGNOSTICS.iter().copied())
}

/// Whether a fixed pre-allow already covers this derived shell rule.
pub(crate) fn fixed_covers(rule: &str) -> bool {
    fixed_shell_rules().any(|r| r == rule || r == strip_git_location(rule))
}

/// Whether a path names a secret-shaped file or directory. This is a
/// conservative grant-time check, not a complete secret detector.
pub(crate) fn secret_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let leaf = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    lower.contains("/.ssh/")
        || lower.ends_with("/.ssh")
        || lower.contains("/.gnupg/")
        || lower.ends_with("/.gnupg")
        || lower.contains("/.config/secrets/")
        || lower.contains("/secrets/")
        || lower.contains("/.aws/")
        || lower.ends_with("/.aws")
        || lower.ends_with("/.docker/config.json")
        || lower.ends_with("/.kube/config")
        || lower.ends_with("/.git/config")
        || leaf == "pi-guard.js"
        || leaf == "pi-hook.sh"
        || lower.starts_with("/proc/") && leaf == "environ"
        || leaf == ".env"
        || leaf.starts_with(".env.")
        || leaf == "credentials"
        || leaf.starts_with("credentials.")
        || leaf.starts_with(".credentials")
        || leaf == "auth.json"
        || leaf == ".netrc"
        || leaf == "_netrc"
        || leaf == ".git-credentials"
        || leaf == ".npmrc"
        || leaf == ".pypirc"
        || leaf.starts_with("id_rsa")
        || leaf.starts_with("id_ed25519")
        || leaf.starts_with("id_ecdsa")
        || leaf.starts_with("id_dsa")
        || lower.contains("/.pi/")
        || lower.ends_with("/.pi")
        || lower.contains("/pi-agent/")
        || lower.ends_with("/pi-agent")
        || lower.contains("/.omp/")
        || lower.ends_with("/.omp")
        || lower.contains("/omp-agent/")
        || lower.ends_with("/omp-agent")
        || lower.contains("/.cline/")
        || lower.ends_with("/.cline")
        || lower.contains("/.codex/")
        || lower.ends_with("/.codex")
        || lower.contains("/.config/gh/")
        || lower.ends_with("/.config/gh")
        || lower.contains("/.config/backlot/")
        || lower.ends_with("/.config/backlot")
        || lower.contains("/.claude/")
        || lower.ends_with("/.claude")
        || lower.contains("/.cursor/")
        || lower.ends_with("/.cursor")
        || lower.contains("/.commandcode/")
        || lower.ends_with("/.commandcode")
        || lower.contains("/.gemini/")
        || lower.ends_with("/.gemini")
        || lower.contains("/.config/cursor/")
        || lower.ends_with("/.config/cursor")
        || lower.contains("/.config/antigravity/")
        || lower.ends_with("/.config/antigravity")
        || lower.contains("/.config/devin/")
        || lower.ends_with("/.config/devin")
        || lower.contains("/.local/share/devin/")
        || lower.ends_with("/.local/share/devin")
}

pub(crate) fn deepest_canonical(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    crate::readonly_path::resolve_path(&abs).unwrap_or_else(|_| path.to_path_buf())
}

/// The exact absolute edit rule a prompt may store: inside one of
/// `roots` after canonicalizing its deepest existing ancestor, with no
/// `..` component and no secret-shaped path. Relative prompt paths are
/// resolved from `cwd` (the role's work area).
pub(crate) fn edit_rule(path: &str, cwd: &Path, roots: &[PathBuf]) -> Result<String, Fail> {
    if path.trim().is_empty() || path.contains(['\n', '\r', '\0']) || path.contains('…') {
        return Err(Fail::refused(
            "an edit prompt without one clean path is once-only",
        ));
    }
    let raw = PathBuf::from(path);
    if raw
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Fail::refused("an edit grant cannot contain `..`"));
    }
    let joined = if raw.is_absolute() {
        raw
    } else {
        cwd.join(raw)
    };
    if !joined.is_absolute() {
        return Err(Fail::refused("an edit grant needs an absolute path"));
    }
    let resolved = crate::readonly_path::resolve_path(&joined)
        .map_err(|_| Fail::refused("an edit grant target cannot be resolved"))?;
    if secret_path(&resolved) {
        return Err(Fail::refused("an edit grant cannot name a secret path"));
    }
    let inside = roots.iter().any(|root| {
        let Ok(root) = crate::readonly_path::resolve_path(root) else {
            return false;
        };
        resolved == root || resolved.starts_with(root)
    });
    if !inside {
        return Err(Fail::refused(
            "an edit grant must stay inside the role's worktree or the studio repository",
        ));
    }
    Ok(resolved.to_string_lossy().into_owned())
}

fn grantable_rules(
    target: &Target,
    state: &StudioState,
    env: &Env,
    dir: &Path,
    person: &str,
) -> Result<Vec<(PermitKind, String, bool)>, Fail> {
    match target {
        Target::Edit(path) => {
            let Some(studio) = state.studio.as_ref() else {
                return Err(Fail::refused("the studio is not ready"));
            };
            let repo = PathBuf::from(&studio.repo);
            let area = crate::workareas::role_dir(dir, &studio.repo, person, studio.no_git);
            let rule = edit_rule(path, &area, &[area.clone(), repo])?;
            Ok(vec![(PermitKind::Edit, rule, false)])
        }
        Target::Shell(command) => {
            if !guard_allows(command, state, env, dir, person) {
                return Err(Fail::refused(
                    "backlot's guard would stop this command, so it cannot be remembered",
                ));
            }
            let rules = crate::permit_rules::coverage(command).map_err(Fail::refused)?;
            Ok(rules
                .into_iter()
                .filter(|r| !fixed_covers(&r.rule))
                .map(|r| (PermitKind::Shell, r.rule, r.outward))
                .collect())
        }
    }
}

/// Optional counted-use and fix-gated retry constraints for a shell permit.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PermitOptions {
    pub(crate) max_uses: Option<u32>,
    pub(crate) retry_after_fix: bool,
    pub(crate) evidence_run: bool,
}

impl PermitOptions {
    pub(crate) fn is_empty(&self) -> bool {
        self.max_uses.is_none() && !self.retry_after_fix && !self.evidence_run
    }
}

/// `approve --scope role|studio`: append the grants and the approval in
/// one locked batch. The grant seqs are deterministic (`p<seq>`), and
/// fixed read-only coverage is not duplicated into the ledger.
#[allow(clippy::too_many_arguments)]
pub(crate) fn approve_scoped_with_ancestry(
    common: &Common,
    env: &Env,
    base: &Path,
    person: &str,
    decision: ApprovalDecision,
    scope: ApprovalScope,
    options: PermitOptions,
    ancestry: &crate::proc_guard::ProcessAncestry,
) -> Result<String, Fail> {
    ancestry.check_cli_gate(crate::proc_guard::CliVerb::Approve { person }, common, env)?;
    let caller = crate::cli::caller(common, env, false)?;
    approve_scoped_caller_with_options(base, env, &caller, person, decision, scope, options)
}

/// Scoped approval for an already validated user caller — shared by the
/// local CLI and the server queue. Only the person answers a prompt, so
/// this refuses every other caller, exactly like the once-only path.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn approve_scoped_caller(
    base: &Path,
    env: &Env,
    caller: &crate::cli::Caller,
    person: &str,
    decision: ApprovalDecision,
    scope: ApprovalScope,
) -> Result<String, Fail> {
    approve_scoped_caller_with_options(
        base,
        env,
        caller,
        person,
        decision,
        scope,
        PermitOptions::default(),
    )
}

/// Scoped approval with optional `--uses` / `--retry-after-fix` / `--evidence` constraints.
pub(crate) fn approve_scoped_caller_with_options(
    base: &Path,
    env: &Env,
    caller: &crate::cli::Caller,
    person: &str,
    decision: ApprovalDecision,
    scope: ApprovalScope,
    options: PermitOptions,
) -> Result<String, Fail> {
    crate::commands::approval_gate(caller)?;
    if decision != ApprovalDecision::Allow {
        return Err(Fail::refused("only an allow decision can be remembered"));
    }
    if options.retry_after_fix && options.max_uses != Some(2) {
        return Err(Fail::usage("--retry-after-fix requires --uses 2"));
    }
    if options.retry_after_fix && scope != ApprovalScope::Role {
        return Err(Fail::refused("--retry-after-fix requires --scope role"));
    }
    let dir = store::studio_dir(base, &caller.studio);
    let by = EventBy {
        role: caller.role.clone(),
        session: caller.session.clone(),
        via: None,
    };
    let events = store::append_many(&dir, |state, next_seq| {
        let attn = state
            .open_attention()
            .find(|a| a.role == person && a.reason == PERMISSION_PROMPT)
            .ok_or_else(|| Fail::refused(format!("no permission prompt open on '{person}'")))?;
        let runner = state
            .roles
            .get(person)
            .and_then(|r| r.actor.as_ref())
            .map(|a| a.runner.clone())
            .unwrap_or_else(|| "cmd".into());
        let target = target(&dir, &runner, attn.seq).ok_or_else(|| {
            Fail::refused("the saved prompt names no command or edit path, so it is once-only")
        })?;
        let rules = grantable_rules(&target, state, env, &dir, person)?;
        if !options.is_empty() && rules.iter().any(|(kind, _, _)| *kind != PermitKind::Shell) {
            return Err(Fail::refused(
                "--uses/--retry-after-fix/--evidence apply only to shell permits",
            ));
        }
        if rules.is_empty() {
            let approval = pending(
                EventKind::RoleApproval {
                    role: person.to_string(),
                    decision,
                },
                &by,
            );
            return Ok(vec![approval]);
        }
        if scope == ApprovalScope::Studio && rules.iter().any(|(_, _, outward)| *outward) {
            return Err(Fail::refused(
                "an outward permit can be remembered only for its role",
            ));
        }
        let key = role_key(state, person);
        let role = (scope == ApprovalScope::Role).then_some(key);
        let mut out = Vec::new();
        for (kind, rule, outward) in &rules {
            let grant_id = format!("p{}", next_seq + out.len() as u64);
            out.push(pending(
                EventKind::PermitGranted {
                    id: grant_id.clone(),
                    scope: match scope {
                        ApprovalScope::Role => PermitScope::Role,
                        ApprovalScope::Studio => PermitScope::Studio,
                        ApprovalScope::Once => unreachable!(),
                    },
                    role: role.clone(),
                    permit_kind: *kind,
                    rule: rule.clone(),
                    outward: *outward,
                    from: attn.seq,
                    runner: runner.clone(),
                },
                &by,
            ));
            if !options.is_empty() {
                // Live prompt approval immediately runs attempt 1 via RoleApproval,
                // so initial_uses = 1 accounts for that execution right away.
                out.push(pending(
                    EventKind::PermitConstraints {
                        id: grant_id,
                        max_uses: options.max_uses,
                        retry_after_fix: options.retry_after_fix,
                        evidence_run: options.evidence_run,
                        initial_uses: 1,
                    },
                    &by,
                ));
            }
        }
        out.push(pending(
            EventKind::RoleApproval {
                role: person.to_string(),
                decision,
            },
            &by,
        ));
        Ok(out)
    })?;
    let granted = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::PermitGranted { .. }))
        .count();
    if granted == 0 {
        Ok("approved; fixed permissions already cover it\n".into())
    } else {
        Ok(format!(
            "approved; remembered {granted} permit{}\n",
            if granted == 1 { "" } else { "s" }
        ))
    }
}

fn permit_json(state: &StudioState, role: Option<&str>) -> serde_json::Value {
    let key = role.map(|r| role_key(state, r));
    let rows: Vec<_> = state
        .permits
        .values()
        .filter(|p| key.as_deref().is_none_or(|k| p.reaches(k)))
        .map(|p| {
            serde_json::json!({
                "id": p.id,
                "scope": p.scope,
                "role": p.role,
                "kind": p.kind,
                "rule": p.rule,
                "outward": p.outward,
                "from": p.from,
                "runner": p.runner,
                "seq": p.seq,
                "ts_ms": p.ts_ms,
                "max_uses": p.max_uses,
                "uses_consumed": p.uses_consumed,
                "retry_after_fix": p.retry_after_fix,
                "evidence_run": p.evidence_run,
                "exhausted": p.is_exhausted(),
            })
        })
        .collect();
    serde_json::Value::Array(rows)
}

/// List grants for a validated user caller; the server queue shares this.
pub(crate) fn permit_list_base(
    base: &Path,
    caller: &crate::cli::Caller,
    role: Option<&str>,
) -> Result<serde_json::Value, Fail> {
    if caller.role != "user" {
        return Err(Fail::refused("permit administration is the user's"));
    }
    let dir = store::studio_dir(base, &caller.studio);
    let state = crate::cli::load(&dir)?;
    Ok(permit_json(&state, role))
}

fn permit_log_json(dir: &Path, role: &str) -> serde_json::Value {
    let path = crate::signals::signals_path(dir, role);
    let Ok(text) = std::fs::read_to_string(path) else {
        return serde_json::Value::Array(Vec::new());
    };
    let mut rows: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|v| v.get("event").and_then(|e| e.as_str()) == Some("PermitAutoAllow"))
        .collect();
    if rows.len() > 100 {
        rows = rows.split_off(rows.len() - 100);
    }
    rows.reverse();
    serde_json::Value::Array(rows)
}

/// Recent read-only auto-allows for a validated user caller.
pub(crate) fn permit_log_base(
    base: &Path,
    caller: &crate::cli::Caller,
    role: &str,
) -> Result<serde_json::Value, Fail> {
    if caller.role != "user" {
        return Err(Fail::refused("permit administration is the user's"));
    }
    if role.is_empty()
        || role.len() > 64
        || !role
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(Fail::usage("bad role name"));
    }
    let dir = store::studio_dir(base, &caller.studio);
    Ok(permit_log_json(&dir, role))
}

/// Revoke one grant for a validated user caller; the server queue shares this.
pub(crate) fn permit_revoke_base(
    base: &Path,
    caller: &crate::cli::Caller,
    id: &str,
) -> Result<String, Fail> {
    if caller.role != "user" {
        return Err(Fail::refused("permit administration is the user's"));
    }
    let dir = store::studio_dir(base, &caller.studio);
    let by = EventBy {
        role: caller.role.clone(),
        session: caller.session.clone(),
        via: caller.via.clone(),
    };
    store::append(&dir, |_, _| {
        Ok::<_, Fail>(pending(
            EventKind::PermitRevoked {
                id: id.to_string(),
                reason: "revoked by user".into(),
            },
            &by,
        ))
    })?;
    Ok(format!("revoked permit {id}"))
}

fn valid_path_grant(
    raw: &str,
    env: &Env,
    state_base: &Path,
    studio_dir: &Path,
) -> Result<String, Fail> {
    if raw.trim().is_empty() || raw.contains(['\n', '\r', '\0']) {
        return Err(Fail::usage("a path permit needs one clean absolute path"));
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(Fail::refused("a path permit needs an absolute path"));
    }
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Fail::refused("a path permit cannot contain `..`"));
    }
    if !path.is_dir() {
        return Err(Fail::refused(
            "a path permit must name an existing directory",
        ));
    }
    let resolved = crate::readonly_path::resolve_path(&path)
        .map_err(|_| Fail::refused("a path permit target cannot be resolved"))?;
    if resolved == Path::new("/") {
        return Err(Fail::refused("a path permit cannot name `/`"));
    }
    // `Path::starts_with` compares whole components. A grant must not
    // be the home directory or any ancestor of it. It must not contain
    // the backlot state directory, where the ledgers would become
    // editable, nor lie inside a studio or archive tree under it.
    if env
        .get("HOME")
        .is_some_and(|h| !h.is_empty() && deepest_canonical(Path::new(h)).starts_with(&resolved))
    {
        return Err(Fail::refused(
            "a path permit cannot name the person's home directory or a parent of it",
        ));
    }
    let state_base = deepest_canonical(state_base);
    let studio_dir = deepest_canonical(studio_dir);
    let ledger_trees = [
        studio_dir,
        state_base.join("studios"),
        crate::store::archive_dir(&state_base),
    ];
    if state_base.starts_with(&resolved) || ledger_trees.iter().any(|d| resolved.starts_with(d)) {
        return Err(Fail::refused(
            "a path permit cannot contain or lie inside the backlot state directory",
        ));
    }
    if secret_path(&resolved) {
        return Err(Fail::refused("a path permit cannot name a secret path"));
    }
    Ok(resolved.to_string_lossy().into_owned())
}

/// Grant one role a filesystem path for git work, for a validated user caller.
pub(crate) fn permit_grant_base(
    base: &Path,
    caller: &crate::cli::Caller,
    env: &Env,
    person: &str,
    path: &str,
    reason: &str,
) -> Result<String, Fail> {
    if caller.role != "user" {
        return Err(Fail::refused("permit administration is the user's"));
    }
    if person.trim().is_empty() || reason.trim().is_empty() {
        return Err(Fail::usage("permit grant needs --person and --reason"));
    }
    let dir = store::studio_dir(base, &caller.studio);
    let rule = valid_path_grant(path, env, base, &dir)?;
    let by = EventBy {
        role: caller.role.clone(),
        session: caller.session.clone(),
        via: caller.via.clone(),
    };
    let mut grant_id = String::new();
    store::append(&dir, |state, next_seq| {
        if !state.roles.contains_key(person) && backlot_model::state::actor_task(person).is_none() {
            return Err(Fail::refused(format!("no role '{person}'")));
        }
        let key = role_key(state, person);
        grant_id = format!("p{next_seq}");
        Ok::<_, Fail>(pending(
            EventKind::PermitGranted {
                id: grant_id.clone(),
                scope: PermitScope::Role,
                role: Some(key),
                permit_kind: PermitKind::Path,
                rule: rule.clone(),
                outward: false,
                from: 0,
                runner: "manual".into(),
            },
            &by,
        ))
    })?;
    Ok(format!(
        "granted path permit {grant_id} for {person}: {rule} ({reason})\n"
    ))
}

/// Pre-grant one role a narrow (optionally counted / fix-gated) shell permit
/// before it hits a live prompt (`initial_uses: 0`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn permit_grant_shell_base(
    base: &Path,
    caller: &crate::cli::Caller,
    env: &Env,
    person: &str,
    command: &str,
    reason: &str,
    options: PermitOptions,
) -> Result<String, Fail> {
    if caller.role != "user" {
        return Err(Fail::refused("permit administration is the user's"));
    }
    if person.trim().is_empty() || command.trim().is_empty() || reason.trim().is_empty() {
        return Err(Fail::usage(
            "permit grant --shell needs --person, --shell and --reason",
        ));
    }
    if options.retry_after_fix && options.max_uses != Some(2) {
        return Err(Fail::usage("--retry-after-fix requires --uses 2"));
    }
    let dir = store::studio_dir(base, &caller.studio);
    let by = EventBy {
        role: caller.role.clone(),
        session: caller.session.clone(),
        via: caller.via.clone(),
    };
    let mut granted_ids = Vec::new();
    store::append_many(&dir, |state, next_seq| {
        if !state.roles.contains_key(person) && backlot_model::state::actor_task(person).is_none() {
            return Err(Fail::refused(format!("no role '{person}'")));
        }
        let rules = grantable_rules(
            &Target::Shell(command.to_string()),
            state,
            env,
            &dir,
            person,
        )?;
        if rules.is_empty() {
            return Err(Fail::refused(
                "fixed read-only permissions already cover this command",
            ));
        }
        let key = role_key(state, person);
        let mut out = Vec::new();
        for (kind, rule, outward) in &rules {
            let id = format!("p{}", next_seq + out.len() as u64);
            granted_ids.push(id.clone());
            out.push(pending(
                EventKind::PermitGranted {
                    id: id.clone(),
                    scope: PermitScope::Role,
                    role: Some(key.clone()),
                    permit_kind: *kind,
                    rule: rule.clone(),
                    outward: *outward,
                    from: 0,
                    runner: "manual".into(),
                },
                &by,
            ));
            if !options.is_empty() {
                out.push(pending(
                    EventKind::PermitConstraints {
                        id,
                        max_uses: options.max_uses,
                        retry_after_fix: options.retry_after_fix,
                        evidence_run: options.evidence_run,
                        initial_uses: 0,
                    },
                    &by,
                ));
            }
        }
        Ok(out)
    })?;
    let mut flags = Vec::new();
    if let Some(m) = options.max_uses {
        flags.push(format!("uses=0/{m}"));
    }
    if options.retry_after_fix {
        flags.push("retry-after-fix".into());
    }
    if options.evidence_run {
        flags.push("evidence".into());
    }
    let suffix = if flags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", flags.join(", "))
    };
    Ok(format!(
        "granted shell permit {} for {person}{suffix}: {command} ({reason})\n",
        granted_ids.join(",")
    ))
}

/// `permit list` / `permit revoke`.
pub(crate) fn permit_with_ancestry(
    common: &Common,
    env: &Env,
    base: &Path,
    cmd: &PermitCmd,
    ancestry: &crate::proc_guard::ProcessAncestry,
) -> Result<String, Fail> {
    ancestry.check_cli_gate(crate::proc_guard::CliVerb::PermsRevoke, common, env)?;
    let caller = crate::cli::caller(common, env, false)?;
    if caller.role != "user" {
        return Err(Fail::refused("permit administration is the user's"));
    }
    let dir = store::studio_dir(base, &caller.studio);
    match cmd {
        PermitCmd::Grant {
            person,
            path,
            shell,
            reason,
            max_uses,
            retry_after_fix,
            evidence_run,
        } => match (path.as_deref(), shell.as_deref()) {
            (Some(p), None) => permit_grant_base(base, &caller, env, person, p, reason),
            (None, Some(s)) => permit_grant_shell_base(
                base,
                &caller,
                env,
                person,
                s,
                reason,
                PermitOptions {
                    max_uses: *max_uses,
                    retry_after_fix: *retry_after_fix,
                    evidence_run: *evidence_run,
                },
            ),
            _ => Err(Fail::usage("pick either --path or --shell")),
        },
        PermitCmd::List { role, json } => {
            let value = permit_list_base(base, &caller, role.as_deref())?;
            if *json {
                Ok(format!(
                    "{}\n",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                ))
            } else {
                let mut out = String::new();
                for row in value.as_array().into_iter().flatten() {
                    let scope = row["scope"].as_str().unwrap_or("role");
                    let who = row["role"].as_str().unwrap_or("studio");
                    let outward = if row["outward"].as_bool() == Some(true) {
                        " outward"
                    } else {
                        ""
                    };
                    let mut tags = Vec::new();
                    if let Some(m) = row["max_uses"].as_u64() {
                        let used = row["uses_consumed"].as_u64().unwrap_or(0);
                        tags.push(format!("uses={used}/{m}"));
                    }
                    if row["retry_after_fix"].as_bool() == Some(true) {
                        tags.push("retry-after-fix".into());
                    }
                    if row["evidence_run"].as_bool() == Some(true) {
                        tags.push("evidence".into());
                    }
                    if row["exhausted"].as_bool() == Some(true) {
                        tags.push("exhausted".into());
                    }
                    let tag_str = if tags.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", tags.join(", "))
                    };
                    out.push_str(&format!(
                        "{} {} {} {:?} {:?}{}{} (from attention {})\n",
                        row["id"].as_str().unwrap_or_default(),
                        scope,
                        who,
                        row["kind"].as_str().unwrap_or_default(),
                        row["rule"].as_str().unwrap_or_default(),
                        outward,
                        tag_str,
                        row["from"].as_u64().unwrap_or_default(),
                    ));
                }
                if out.is_empty() {
                    out.push_str("no active permits\n");
                }
                Ok(out)
            }
        }
        PermitCmd::Log { role, json } => {
            let value = permit_log_base(base, &caller, role)?;
            if *json {
                Ok(format!(
                    "{}\n",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                ))
            } else {
                let mut out = String::new();
                for row in value.as_array().into_iter().flatten() {
                    out.push_str(&format!(
                        "{} {} {} {}\n",
                        row["ts_ms"].as_u64().unwrap_or_default(),
                        row["decision"].as_str().unwrap_or("allow"),
                        row["reason"].as_str().unwrap_or_default(),
                        row["command"].as_str().unwrap_or_default(),
                    ));
                }
                if out.is_empty() {
                    out.push_str("no read-only auto-allows\n");
                }
                Ok(out)
            }
        }
        PermitCmd::Revoke { id } => {
            let by = EventBy {
                role: caller.role,
                session: caller.session,
                via: None,
            };
            store::append(&dir, |_, _| {
                Ok::<_, Fail>(pending(
                    EventKind::PermitRevoked {
                        id: id.clone(),
                        reason: "revoked by user".into(),
                    },
                    &by,
                ))
            })?;
            Ok(format!("revoked permit {id}\n"))
        }
    }
}
