//! Devin: like codex the runner assigns the session id — `devin list
//! --format json` in the role's working directory finds it after
//! launch. No effort flag: the depth is part of the model id. A resume
//! ignores `--prompt-file`, so the prompt is not part of its argv.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::ActorIdentity;

use super::hook_files::{hooks_member_json, hooks_member_json_bin, work_dir_of};
use super::policy::RoleGrants;
use super::profile::Profile;
use super::splice::splice_member;
use super::{Launch, LaunchCtx, PlanError, Prep, PrepNote, Session};
use crate::driver::MachineDriver;

pub const DEVIN_PREP_FAILED: &str = "devin prep failed";

/// Per-work-area devin hook configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct DevinPrep {
    /// `<cwd>/.devin/config.local.json`.
    pub config: PathBuf,
    /// `<studio>/roles/<role>/signals.jsonl`.
    pub signals: PathBuf,
    /// The role's read-only pre-allow rules — one `Exec(<cmd>)` entry
    /// under `permissions.allow`, in Devin's own rule syntax. Devin's
    /// rules are prefix matches (`Exec(ls)` permits `ls -a`), so there
    /// is no separate ` *` form. Devin's own `--permission-mode smart`
    /// stays the gate; these only spare the role a prompt for the
    /// forensics every role runs.
    pub allow: Vec<String>,
    /// When true, add `Write(*)` to `permissions.deny`.
    pub readonly: bool,
}

pub(crate) const HOOK_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Stop",
    "SessionEnd",
];

/// The pre-allow rules a studio role's `permissions.allow` gets:
/// `Exec(backlot)` — every `backlot` command, as claude's
/// `Bash(backlot *)` and cursor's and cmd's `Shell(backlot)`; backlot
/// itself refuses what a role may not do and turns outward actions into
/// cards — then one `Exec(<cmd>)` per shared read-only command
/// ([`super::READ_ONLY`]). Without the first rule Devin's smart judge
/// stopped `backlot progress`, `guide` and `deliver` as "sending
/// repository contents to an unknown destination", and every such stop
/// went to the person. Devin's rules are prefix-matched on the command
/// line (`Exec(ls)` permits `ls -a`, `Exec(grep)` permits `grep -n x`),
/// so a single entry per command is the whole rule; there is no ` *`
/// form and no `Bash(...)`. Nothing a role's job adds (an actor's
/// commits, the director's merge, a check's `run`) is pre-allowed here:
/// Devin takes no argv allow list and its smart mode governs the rest.
#[cfg(test)]
pub(crate) fn allow_rules() -> Vec<String> {
    let grants = RoleGrants::for_role("producer", &[], Profile::Standard);
    render_allow_rules(&grants)
}

/// The overseer's command set for Hollywood in Devin's `Exec(<cmd>)` form.
#[cfg(test)]
pub(crate) fn hollywood_allow_rules() -> Vec<String> {
    let grants = RoleGrants::for_role("hollywood", &[], Profile::Standard);
    render_allow_rules(&grants)
}

/// Render the grants as Devin's `Exec(<cmd>)` entries. Smart mode owns
/// the write and check half, so the renderer deliberately reads only
/// the backlot, read-only and overseer groups.
pub(crate) fn render_allow_rules(grants: &RoleGrants) -> Vec<String> {
    if let Some(commands) = grants.hollywood {
        return commands.iter().map(|cmd| format!("Exec({cmd})")).collect();
    }
    let mut rules = Vec::new();
    if grants.backlot {
        rules.push("Exec(backlot)".to_string());
    }
    for cmd in &grants.read_only {
        rules.push(format!("Exec({cmd})"));
    }
    rules
}

/// Build or byte-preservingly splice `<cwd>/.devin/config.local.json`:
/// `hooks` and — when `allow` is non-empty or `readonly` sets
/// `permissions.deny` — `permissions`. Every other key keeps its bytes.
#[cfg(test)]
pub(crate) fn config_content(existing: Option<&[u8]>, signals: &Path, allow: &[String]) -> Vec<u8> {
    config_content_for(existing, signals, allow, false)
}

fn config_content_for(
    existing: Option<&[u8]>,
    signals: &Path,
    allow: &[String],
    readonly: bool,
) -> Vec<u8> {
    let text = existing.and_then(|b| std::str::from_utf8(b).ok());
    let hooks_json = hooks_member_json(text, HOOK_EVENTS, true, "devin", signals);
    let fresh = || format!("{{\"hooks\":{hooks_json}}}\n").into_bytes();
    let Some(raw) = text else {
        return with_permissions(fresh(), allow, readonly);
    };
    match splice_member(raw.trim(), "hooks", &hooks_json) {
        Some(spliced) => with_permissions(format!("{spliced}\n").into_bytes(), allow, readonly),
        None => with_permissions(fresh(), allow, readonly),
    }
}

/// Splice `permissions.allow` (when non-empty) and `Write(*)` into
/// `permissions.deny` (when `readonly`) while preserving any other
/// `permissions` entries. A file that no longer parses stays unchanged.
fn with_permissions(bytes: Vec<u8>, allow: &[String], readonly: bool) -> Vec<u8> {
    if allow.is_empty() && !readonly {
        return bytes;
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return bytes;
    };
    let mut permissions: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str::<serde_json::Value>(text.trim())
            .ok()
            .and_then(|v| v.get("permissions").and_then(|p| p.as_object()).cloned())
            .unwrap_or_default();
    if !allow.is_empty() {
        permissions.insert("allow".into(), serde_json::json!(allow));
    }
    if readonly {
        let mut deny = permissions
            .get("deny")
            .and_then(|d| d.as_array())
            .cloned()
            .unwrap_or_default();
        if !deny.iter().any(|v| v.as_str() == Some("Write(*)")) {
            deny.push(serde_json::json!("Write(*)"));
        }
        permissions.insert("deny".into(), serde_json::Value::Array(deny));
    }
    let value = serde_json::to_string(&serde_json::Value::Object(permissions)).unwrap_or_default();
    match splice_member(text.trim(), "permissions", &value) {
        Some(spliced) => format!("{spliced}\n").into_bytes(),
        None => bytes,
    }
}

/// Write `.devin/config.local.json` and exclude it if new; skip without
/// dirtying when the repo already tracks it.
#[cfg_attr(not(test), allow(dead_code))]
pub fn prepare(p: &DevinPrep) -> Result<Option<PrepNote>, String> {
    prepare_with(&crate::driver::LocalDriver::new(), p, None)
}

/// [`prepare`] through a driver, so the settings file, its exclude edit
/// and the `git ls-files` probe land on the machine (B4 slice 4).
/// `backlot` overrides the hook command's program (a machine role's, so
/// its hooks reach the machine's binary); `None` uses this exe.
pub fn prepare_with(
    driver: &dyn MachineDriver,
    p: &DevinPrep,
    backlot: Option<&str>,
) -> Result<Option<PrepNote>, String> {
    const REL: &str = ".devin/config.local.json";
    let cwd = work_dir_of(&p.config);
    if super::hook_files::is_tracked_with(driver, cwd, REL) {
        return Ok(Some(PrepNote::HooksUnavailable(REL)));
    }
    let was_new = driver.read_file(&p.config).is_err();
    let dir = p.config.parent().unwrap_or_else(|| Path::new("."));
    driver
        .create_dir_all(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let existing = driver.read_file(&p.config).ok().map(String::into_bytes);
    let bytes = if let Some(backlot) = backlot {
        let cmd = super::hook_files::hook_command_bin(backlot, "devin", &p.signals);
        config_content_with_cmd(existing.as_deref(), &cmd, &p.allow, p.readonly)
    } else {
        config_content_for(existing.as_deref(), &p.signals, &p.allow, p.readonly)
    };
    driver
        .write_file_mode(&p.config, &bytes, 0o600)
        .map_err(|e| format!("{}: {e}", p.config.display()))?;
    super::hook_files::maybe_exclude_new_with(driver, cwd, was_new, REL)?;
    Ok(None)
}

/// [`config_content_for`] from a ready hook command — the machine's
/// `backlot` for a machine role (B4 slice 4).
fn config_content_with_cmd(
    existing: Option<&[u8]>,
    cmd: &str,
    allow: &[String],
    readonly: bool,
) -> Vec<u8> {
    let text = existing.and_then(|b| std::str::from_utf8(b).ok());
    let hooks_json = hooks_member_json_bin(text, HOOK_EVENTS, true, cmd);
    let fresh = || format!("{{\"hooks\":{hooks_json}}}\n").into_bytes();
    let Some(raw) = text else {
        return with_permissions(fresh(), allow, readonly);
    };
    match splice_member(raw.trim(), "hooks", &hooks_json) {
        Some(spliced) => with_permissions(format!("{spliced}\n").into_bytes(), allow, readonly),
        None => with_permissions(fresh(), allow, readonly),
    }
}

/// The models `devin --model` is offered: `adaptive`, the SWE-2.1
/// and SWE-2 families (the runner's own) and one `-high` variant per
/// third-party family — `devin models` prints over a thousand
/// ids on the measured account, the depth baked into each one, so
/// the catalog names the headliners and free text covers the rest.
pub const MODELS: &[&str] = &[
    "adaptive",
    "swe-2-1-max",
    "swe-2-1-xhigh",
    "swe-2-1-high",
    "swe-2-1-medium",
    "swe-2-1-max-lightning",
    "swe-2-1-high-lightning",
    "swe-2-max",
    "swe-2-high",
    "swe-2-medium",
    "swe-2-max-lightning",
    "swe-2-high-lightning",
    "swe-2-medium-lightning",
    "swe-2-flash-max",
    "swe-2-flash-high",
    "swe-2-flash-medium",
    "claude-opus-5-5-high",
    "claude-sonnet-5-5-high",
    "claude-opus-5-high",
    "claude-opus-4-8-high",
    "claude-opus-4-7-high",
    "claude-fable-5-2-high",
    "claude-fable-5-1-high",
    "claude-5-fable-high",
    "claude-sonnet-5-high",
    "claude-haiku-5-5-high",
    "gpt-6-2-astra-high",
    "gpt-6-astra-high",
    "gpt-6-sol-high",
    "gpt-6-luna-high",
    "gpt-5-6-sol-high",
    "gpt-5-6-terra-high",
    "gemini-4-carbon-high",
    "gemini-4-neon-high",
    "gemini-4-hydrogen-high",
    "gemini-4-argon-high",
    "gemini-3-8-flash-high",
    "gemini-3-7-flash-high",
    "kimi-k3-1-pro-high",
    "glm-5-3-high",
];

pub fn plan(identity: &ActorIdentity, ctx: &LaunchCtx) -> Result<Launch, PlanError> {
    let profile = Profile::parse(&identity.permission_profile)?;
    let readonly = profile.is_readonly();
    let grants = RoleGrants::for_role(ctx.role, ctx.checks, profile);
    let mut argv = vec!["devin".to_string()];
    if let Some(id) = ctx.resume {
        argv.extend(["-r".into(), id.to_string()]);
    }
    argv.extend([
        "--model".into(),
        identity.model.clone(),
        "--permission-mode".into(),
        "smart".into(),
        "--respect-workspace-trust".into(),
        "false".into(),
    ]);
    if ctx.resume.is_none()
        && let Some(f) = ctx.prompt
    {
        argv.extend(["--prompt-file".into(), f.to_string()]);
    }
    Ok(Launch {
        argv,
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: Some(Prep::Devin(DevinPrep {
            config: Path::new(ctx.cwd).join(".devin").join("config.local.json"),
            signals: Path::new(ctx.studio_dir)
                .join("roles")
                .join(ctx.role)
                .join("signals.jsonl"),
            // Hollywood uses the shared overseer set; studio roles use the
            // shared read-only set. Smart mode governs the rest.
            allow: render_allow_rules(&grants),
            readonly,
        })),
    })
}
