//! pi coding agent (`@earendil-works/pi-coding-agent` 1.8.0): interactive
//! TUI launched with `--agent-dir` and `--session-dir` inside the role's
//! own directory, `--no-extensions -e <role_dir>/pi-guard.js`, and
//! `--no-mcp`. Every role gets a pre-assigned session uuid (`--session-id`
//! on start, `--session` on resume) read directly from argv, plus
//! `PI_PROGRAM_STATUS=1` for native status and `PI_SKIP_VERSION_CHECK=1`.
//!
//! Per-launch prep ([`prepare_with`]) runs before start and resume:
//! creates and chmods `0700` `pi-agent` and `pi-sessions`, links
//! required `models.json` and optional `auth.json` from the user's
//! `~/.pi/agent`, and writes `0600` `settings.json`, `0600`
//! `pi-signals.jsonl`, `0700` `pi-hook.sh`, and `0600` `pi-guard.js`.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use backlot_model::ActorIdentity;

use crate::driver::MachineDriver;

use super::profile::Profile;
use super::{Launch, LaunchCtx, PlanError, Prep, Session};

/// Recommended pi model ids (`<provider>/<id>`). Any well-formed
/// `<provider>/<id>` string is also accepted as free text.
pub const MODELS: &[&str] = &[
    "opendesign/deepseek-v4.1-flash-eco",
    "opendesign/deepseek-v4.1-flash",
];

/// `prepare` could not set up the role's pi files — the role does not start.
pub const PI_PREP_FAILED: &str = "pi prep failed";
/// The cast model does not match pi's `<provider>/<id>` shape.
pub const MODEL_NOT_SUPPORTED: &str = "model not supported";
/// The cast effort is not one pi's `--thinking` takes.
pub const EFFORT_NOT_SUPPORTED: &str = "effort not supported";

/// Minimum `compaction.reserveTokens` written to `pi-agent/settings.json`
/// (matching pi's own `DEFAULT_COMPACTION_SETTINGS.reserveTokens`).
const MIN_RESERVE_TOKENS: u64 = 16_384;
/// Default `compaction.keepRecentTokens` when a model's context window is
/// unknown or not larger than the target compaction threshold.
const DEFAULT_KEEP_RECENT_TOKENS: u64 = 20_000;

/// Look up `contextWindow` for `<provider>/<id>` in pi's `models.json`.
pub(crate) fn lookup_context_window(models_json: &[u8], model: &str) -> Option<u64> {
    let (provider, id) = model.split_once('/')?;
    let root: serde_json::Value = serde_json::from_slice(models_json).ok()?;
    let models = root
        .get("providers")?
        .get(provider)?
        .get("models")?
        .as_array()?;
    models.iter().find_map(|entry| {
        (entry.get("id").and_then(serde_json::Value::as_str) == Some(id))
            .then(|| {
                entry
                    .get("contextWindow")
                    .and_then(serde_json::Value::as_u64)
            })
            .flatten()
    })
}

/// Build `pi-agent/settings.json`: quiet startup, never trust project folders
/// automatically, and auto-compaction tuned so `shouldCompact(ctx, window)`
/// (`ctx > window - reserveTokens`) triggers at `target_tokens` whenever
/// `models.json` reports a larger `contextWindow` (such as 1M-token DeepSeek
/// models where pi's 16k default reserve would let context grow to ~1M).
pub(crate) fn settings_json(context_window: Option<u64>, target_tokens: u32) -> String {
    let target = u64::from(target_tokens);
    let (reserve_tokens, keep_recent_tokens) = match context_window {
        Some(win) if win > target => (
            (win - target).max(MIN_RESERVE_TOKENS),
            (target / 5).clamp(16_000, 32_000).min(target / 2),
        ),
        _ => (MIN_RESERVE_TOKENS, DEFAULT_KEEP_RECENT_TOKENS),
    };
    format!(
        "{{\"quietStartup\":true,\"defaultProjectTrust\":\"never\",\"compaction\":{{\"enabled\":true,\"reserveTokens\":{reserve_tokens},\"keepRecentTokens\":{keep_recent_tokens}}}}}\n"
    )
}

fn is_provider_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

fn is_model_id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-')
}

/// Validate pi's `<provider>/<id>` model string.
pub fn valid_model(model: &str) -> Result<(), PlanError> {
    let bad = || PlanError {
        reason: MODEL_NOT_SUPPORTED,
        detail: format!(
            "pi model '{model}' must be <provider>/<id> (for example '{}')",
            MODELS[0]
        ),
    };
    let Some((provider, id)) = model.split_once('/') else {
        return Err(bad());
    };
    if provider.is_empty()
        || provider.starts_with('-')
        || matches!(provider, "." | "..")
        || !provider.bytes().all(is_provider_byte)
    {
        return Err(bad());
    }
    if id.is_empty()
        || id.starts_with('-')
        || id.ends_with('/')
        || id.contains("//")
        || !id.bytes().all(is_model_id_byte)
        || id.split('/').any(|seg| matches!(seg, "" | "." | ".."))
    {
        return Err(bad());
    }
    Ok(())
}

/// Map backlot's effort word onto pi's `--thinking` flag value, with
/// `none` mapped to pi's `off`.
pub fn thinking(effort: Option<&str>) -> Result<Option<&'static str>, PlanError> {
    match effort {
        None => Ok(None),
        Some("none") => Ok(Some("off")),
        Some("low") => Ok(Some("low")),
        Some("medium") => Ok(Some("medium")),
        Some("high") => Ok(Some("high")),
        Some("xhigh") => Ok(Some("xhigh")),
        Some("max") => Ok(Some("max")),
        Some(other) => Err(PlanError {
            reason: EFFORT_NOT_SUPPORTED,
            detail: format!(
                "effort '{other}' is not one pi's --thinking takes (none, low, medium, high, xhigh, max)"
            ),
        }),
    }
}

/// Everything the stage prepares in `roles/<role>/` before launching pi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiPrep {
    /// Whether this role runs under `readonly` (prevents `apply_permits`
    /// from adding write path rules to `hook_content`).
    pub readonly: bool,
    /// `<studio>/roles/<role>/pi-agent` — mode `0700`.
    pub agent_dir: PathBuf,
    /// `<studio>/roles/<role>/pi-sessions` — mode `0700`.
    pub sessions_dir: PathBuf,
    /// Contents of `pi-agent/settings.json` — written mode `0600`.
    pub settings_content: String,
    /// `<provider>/<id>` model string used to resolve `contextWindow` from
    /// the target host's `~/.pi/agent/models.json` in [`prepare_with`].
    pub model: String,
    /// Target compaction threshold in tokens (`[compaction]` or role default).
    pub compact_tokens: u32,
    /// `<studio>/roles/<role>/pi-signals.jsonl` — written mode `0600`.
    pub signals: PathBuf,
    /// `<studio>/roles/<role>/pi-hook.sh` — written mode `0700`.
    pub hook: PathBuf,
    /// Shell hook script bytes (from `cline_hook::script` / `script_readonly`).
    pub hook_content: String,
    /// `<studio>/roles/<role>/pi-guard.js` — written mode `0600`.
    pub guard: PathBuf,
    /// Fail-closed ESM extension bytes (from `pi_guard::guard_script`).
    pub guard_content: String,
    /// Explicit shared home directory from the hub's `stage_env["HOME"]`;
    /// `None` on a machine role so [`prepare_with`] asks `driver.home_dir()`.
    pub shared_home: Option<PathBuf>,
}

fn io(what: &'static str) -> impl FnOnce(io::Error) -> String {
    move |e| format!("{what}: {e}")
}

/// Create the role's isolated pi tree locally before launch or resume.
#[cfg(test)]
pub fn prepare(prep: &PiPrep) -> Result<(), String> {
    prepare_with(&crate::driver::LocalDriver::new(), prep)
}

/// [`prepare`] through a [`MachineDriver`], so hub and machine roles
/// share the same setup path and file modes.
pub fn prepare_with(driver: &dyn MachineDriver, prep: &PiPrep) -> Result<(), String> {
    let home = match &prep.shared_home {
        Some(home) => home.clone(),
        None => driver.home_dir().map_err(io("pi shared HOME"))?,
    };
    let shared_agent = home.join(".pi").join("agent");
    let shared_models = shared_agent.join("models.json");
    let shared_auth = shared_agent.join("auth.json");

    if let Some(parent) = prep
        .signals
        .parent()
        .filter(|p| !p.as_os_str().is_empty() && Some(*p) != prep.agent_dir.parent())
    {
        driver.create_dir_all(parent).map_err(io("pi role dir"))?;
    }
    driver
        .create_dir_all(&prep.agent_dir)
        .map_err(io("pi-agent"))?;
    driver
        .set_dir_mode(&prep.agent_dir, 0o700)
        .map_err(io("pi-agent mode"))?;
    driver
        .create_dir_all(&prep.sessions_dir)
        .map_err(io("pi-sessions"))?;
    driver
        .set_dir_mode(&prep.sessions_dir, 0o700)
        .map_err(io("pi-sessions mode"))?;
    if let Some(role_dir) = prep
        .agent_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        let tmp_dir = role_dir.join("tmp");
        driver.create_dir_all(&tmp_dir).map_err(io("pi tmp"))?;
        driver
            .set_dir_mode(&tmp_dir, 0o700)
            .map_err(io("pi tmp mode"))?;
    }

    driver
        .link_file(&shared_models, &prep.agent_dir.join("models.json"))
        .map_err(io("pi-agent models.json"))?;
    driver
        .link_file_if_exists(&shared_auth, &prep.agent_dir.join("auth.json"))
        .map_err(io("pi-agent auth.json"))?;

    let settings_body = if prep.compact_tokens > 0 && !prep.model.is_empty() {
        let win = driver
            .read_file(&shared_models)
            .ok()
            .and_then(|text| lookup_context_window(text.as_bytes(), &prep.model));
        settings_json(win, prep.compact_tokens)
    } else {
        prep.settings_content.clone()
    };
    driver
        .write_file_mode(
            &prep.agent_dir.join("settings.json"),
            settings_body.as_bytes(),
            0o600,
        )
        .map_err(io("pi-agent settings.json"))?;
    driver
        .write_file_mode(&prep.signals, b"", 0o600)
        .map_err(io("pi-signals.jsonl"))?;
    driver
        .write_file_mode(&prep.hook, prep.hook_content.as_bytes(), 0o700)
        .map_err(io("pi-hook.sh"))?;
    driver
        .write_file_mode(&prep.guard, prep.guard_content.as_bytes(), 0o600)
        .map_err(io("pi-guard.js"))?;
    Ok(())
}

/// The read roots the guard's native `ls`/`find`/`grep` may traverse: the
/// role's work area, the studio state directory, `work/integration`, the
/// studio's bound repo and its configured `readonly_roots`. The work
/// area is already the studio repo for producer and writer; a director's
/// integration worktree gets the bound repo as an extra root. A machine
/// role's paths are machine paths, so the hub ledger is not inspected
/// there. Every path still goes through the role's hook for its final
/// verdict, and the guard keeps `.git` and secret paths shielded.
pub(super) fn guard_read_roots(ctx: &LaunchCtx<'_>) -> Vec<PathBuf> {
    let studio = Path::new(ctx.studio_dir);
    let mut roots = vec![
        PathBuf::from(ctx.cwd),
        studio.to_path_buf(),
        studio.join("work").join("integration"),
    ];
    if !ctx.machine
        && let Ok(state) = crate::store::load_state(studio)
        && let Some(cfg) = state.studio.as_ref()
    {
        roots.push(PathBuf::from(&cfg.repo));
        let env = crate::cli::Env {
            vars: ctx.stage_env.clone(),
        };
        roots.extend(crate::guard::sanitize_readonly_roots(
            &cfg.readonly_roots,
            Some(studio),
            &env,
        ));
    }
    roots.retain(|p| !p.as_os_str().is_empty() && p.is_absolute());
    roots.sort();
    roots.dedup();
    roots
}

/// Build pi's argv, env, pre-assigned session handle, and per-launch prep.
pub fn plan(identity: &ActorIdentity, ctx: &LaunchCtx) -> Result<Launch, PlanError> {
    valid_model(&identity.model)?;
    let thinking = thinking(identity.effort.as_deref())?;
    let profile = Profile::parse(&identity.permission_profile)?;
    let readonly = profile.is_readonly();
    let shared_home = if ctx.machine {
        None
    } else {
        let home = ctx
            .stage_env
            .get("HOME")
            .map(String::as_str)
            .filter(|h| !h.is_empty())
            .ok_or_else(|| PlanError {
                reason: PI_PREP_FAILED,
                detail: "stage environment has no HOME for pi shared ~/.pi/agent/models.json"
                    .into(),
            })?;
        Some(PathBuf::from(home))
    };

    let role_dir = Path::new(ctx.studio_dir).join("roles").join(ctx.role);
    let agent_dir = role_dir.join("pi-agent");
    let sessions_dir = role_dir.join("pi-sessions");
    let signals = role_dir.join("pi-signals.jsonl");
    let hook = role_dir.join("pi-hook.sh");
    let guard = role_dir.join("pi-guard.js");

    let allowed = super::pi_hook::allow_commands_for(ctx.role, ctx.checks, readonly);
    let spec = super::cline_hook::Spec {
        worktree: ctx.cwd,
        signals: &signals,
        allowed: &allowed,
        role: ctx.role,
    };
    let hook_content = if readonly {
        super::pi_hook::script_readonly(&spec)
    } else {
        super::pi_hook::script(&spec)
    };
    let read_roots = guard_read_roots(ctx);
    let guard_content = super::pi_guard::guard_script(&hook, Path::new(ctx.cwd), &read_roots);

    let mut argv: Vec<String> = vec!["pi".into(), "--model".into(), identity.model.clone()];
    if let Some(effort) = thinking {
        argv.extend(["--thinking".into(), effort.into()]);
    }
    argv.extend([
        "--agent-dir".into(),
        agent_dir.to_string_lossy().into_owned(),
        "--session-dir".into(),
        sessions_dir.to_string_lossy().into_owned(),
    ]);
    let session_id = match ctx.resume {
        Some(id) => {
            argv.extend(["--session".into(), id.to_string()]);
            id.to_string()
        }
        None => {
            let id = super::uuid_v4();
            argv.extend(["--session-id".into(), id.clone()]);
            id
        }
    };
    argv.extend([
        "--no-extensions".into(),
        "-e".into(),
        guard.to_string_lossy().into_owned(),
        "--no-mcp".into(),
    ]);
    if (ctx.resume.is_none() || backlot_model::caps::PI.resume_keeps_prompt)
        && let Some(p) = ctx.prompt.filter(|p| !p.is_empty())
    {
        if p.starts_with(['@', '-']) {
            argv.push(format!(" {p}"));
        } else {
            argv.push(p.into());
        }
    }

    let mut env = BTreeMap::new();
    env.insert("PI_PROGRAM_STATUS".into(), "1".into());
    env.insert("PI_SKIP_VERSION_CHECK".into(), "1".into());
    env.insert(
        "TMPDIR".into(),
        role_dir.join("tmp").to_string_lossy().into_owned(),
    );

    let compact_tokens = super::compact_tokens_for(ctx);
    let context_window = shared_home
        .as_ref()
        .and_then(|home| std::fs::read(home.join(".pi/agent/models.json")).ok())
        .and_then(|bytes| lookup_context_window(&bytes, &identity.model));
    let settings_content = settings_json(context_window, compact_tokens);

    Ok(Launch {
        argv,
        env,
        session: Session::Chosen(session_id),
        hooks: None,
        prep: Some(Prep::Pi(PiPrep {
            readonly,
            agent_dir,
            sessions_dir,
            settings_content,
            model: identity.model.clone(),
            compact_tokens,
            signals,
            hook,
            hook_content,
            guard,
            guard_content,
            shared_home,
        })),
    })
}
