//! oh-my-pi (`omp` v19.4.7+): interactive TUI launched with a per-role
//! `--config` overlay (`omp-config.yml`), private `--session-dir`
//! (`omp-sessions`), isolated `PI_CODING_AGENT_DIR` (`omp-agent`), restricted
//! `--tools`, and `--no-extensions -e <role_dir>/omp-guard.js`.
//!
//! Every role gets a pre-assigned session uuid (`--session-id` on fresh start,
//! `--resume` on resume) read directly from argv, native OSC 7501 status
//! (`terminal.programStatus: true`), and native token-threshold compaction
//! (`compaction.thresholdTokens`).
//!
//! Security & permissions: `omp-config.yml` sets `tools.approvalMode: yolo`
//! with explicit denies for every disabled tool (plus `write`/`edit`/
//! `apply_patch`/`ast_edit` on `readonly` roles), while `omp-guard.js` gates
//! every active tool call synchronously through `omp-hook.sh` and 3-verdict
//! `backlot hook omp` (`allow` / `ask` / `deny`, opening `ctx.ui.confirm` on
//! `ask`), filters `grep`/`glob` `tool_result` trees fail-closed, disables
//! interactive `!` (`user_bash`), and trips a loop breaker on 5 consecutive
//! identical tool errors.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::ActorIdentity;
use backlot_model::event::CheckDecl;

use super::profile::Profile;
use super::{Launch, LaunchCtx, PlanError, Prep, Session};

/// Recommended omp model ids (ClinePass and Ark providers). Any valid
/// `<provider>/<id>` model string is accepted at launch.
pub const MODELS: &[&str] = &[
    "cline-pass/cline-pass/deepseek-v4.1-flash-1017",
    "cline-pass/cline-pass/deepseek-v4.1-flash",
    "cline-pass/cline-pass/deepseek-v4-pro",
    "cline-pass/cline-pass/glm-5.3",
    "cline-pass/cline-pass/glm-5.3-flash",
    "cline-pass/cline-pass/kimi-k3",
    "cline-pass/cline-pass/kimi-k3.1-pro",
    "cline-pass/cline-pass/mimo-v2.6-flash",
    "cline-pass/cline-pass/mimo-v2.6-pro",
    "cline-pass/cline-pass/minimax-m3",
    "cline-pass/cline-pass/minimax-m3.1-flash",
    "cline-pass/cline-pass/muse-spark-1.3-contributor",
    "cline-pass/cline-pass/qwen3.7-max",
    "cline-pass/cline-pass/qwen3.7-plus",
    "cline-pass/cline-pass/qwen3.8-max",
];

/// The attention reason a failed `prepare` raises.
pub const OMP_PREP_FAILED: &str = "omp prep failed";
/// The cast effort is not one omp's `--thinking` takes.
pub const EFFORT_NOT_SUPPORTED: &str = "effort not supported";

/// The `--thinking` value for a cast effort: the caps' levels, with
/// `none` mapped to omp's `off`. Anything else is a refusal.
pub fn thinking(effort: Option<&str>) -> Result<Option<&'static str>, PlanError> {
    let Some(effort) = effort else {
        return Ok(None);
    };
    let mapped = match effort {
        "none" => "off",
        "low" => "low",
        "medium" => "medium",
        "high" => "high",
        "xhigh" => "xhigh",
        "max" => "max",
        other => {
            return Err(PlanError {
                reason: EFFORT_NOT_SUPPORTED,
                detail: format!(
                    "effort '{other}' is not one omp's --thinking takes (none, low, medium, high, xhigh, max)"
                ),
            });
        }
    };
    Ok(Some(mapped))
}

/// Static shell allow rules embedded in `omp-hook.sh`: only `hollywood` keeps
/// its exact overseer list; every studio role returns empty so all shell
/// commands delegate to `backlot hook omp` (matching `pi-hook.sh`).
pub fn allow_commands_for(role: &str, checks: &[CheckDecl], readonly: bool) -> Vec<String> {
    super::pi_hook::allow_commands_for(role, checks, readonly)
}

/// Built-in tools passed to `omp --tools`: strictly the guarded set handled by
/// `omp-guard.js` (writable roles omit `eval`, `ask`, `task`, `debug`, `lsp`,
/// `ast_edit`, `web_search`; `readonly` roles also omit `edit`, `write`).
pub fn tools_csv(readonly: bool) -> &'static str {
    if readonly {
        "read,bash,grep,glob,todo"
    } else {
        "read,edit,write,bash,grep,glob,todo"
    }
}

/// The per-role `--config` overlay (`omp-config.yml`):
/// - enables native OSC 7501 (`terminal.programStatus: true`),
/// - configures native token-threshold compaction (`compaction.thresholdTokens`),
/// - runs `tools.approvalMode: yolo` so `omp-guard.js` owns all bash/file
///   allow/ask/deny decisions without duplicate prompts while denying every
///   disabled tool (and write tools on `readonly` roles) as defense in depth,
/// - disables background LLM/network/daemon overhead (`skills`, `lsp`, `mcp`,
///   `composer.predictions`, `spelling.autocomplete`, `recap`, `ttsr`,
///   `providers.cacheWarming`, auto-update, autoQA, telemetry, cross-instance
///   tasks).
pub fn config_yaml(readonly: bool, compact_tokens: u32) -> String {
    let denies = if readonly {
        "    eval: deny\n    ask: deny\n    task: deny\n    debug: deny\n    lsp: deny\n    ast_edit: deny\n    web_search: deny\n    write: deny\n    edit: deny\n    apply_patch: deny\n"
    } else {
        "    eval: deny\n    ask: deny\n    task: deny\n    debug: deny\n    lsp: deny\n    ast_edit: deny\n    web_search: deny\n"
    };
    let compaction = if compact_tokens > 0 {
        format!(
            "compaction:\n  enabled: true\n  thresholdTokens: {compact_tokens}\n  midTurnEnabled: true\n  supersedeReads: true\n  dropUseless: true\n"
        )
    } else {
        "compaction:\n  enabled: true\n  midTurnEnabled: true\n  supersedeReads: true\n  dropUseless: true\n"
            .to_string()
    };
    format!(
        "terminal:\n  programStatus: true\n\
         {compaction}\
         tools:\n  approvalMode: yolo\n  approval:\n{denies}\
         web_search:\n  enabled: false\n\
         fetch:\n  enabled: false\n\
         lsp:\n  enabled: false\n\
         mcp:\n  enableProjectConfig: false\n  shared: false\n\
         skills:\n  enabled: false\n\
         ttsr:\n  enabled: false\n\
         startup:\n  quiet: true\n  checkUpdate: false\n  setupWizard: false\n  changelogMode: hidden\n\
         update:\n  auto: false\n\
         marketplace:\n  autoUpdate: off\n\
         dev:\n  autoqa: false\n\
         telemetry:\n  otlpExportEnabled: false\n\
         composer:\n  predictions: false\n\
         spelling:\n  autocomplete: off\n\
         recap:\n  enabled: false\n\
         providers:\n  cacheWarming: off\n\
         task:\n  crossInstance: false\n  peerMessaging: false\n"
    )
}

/// Everything the stage prepares in `roles/<role>/` before launching omp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpPrep {
    /// Whether this role runs under `readonly` (prevents `apply_permits`
    /// from adding write path rules to `hook_content`).
    pub readonly: bool,
    /// `roles/<role>/omp-config.yml` — written mode 0600.
    pub config: PathBuf,
    /// The overlay's bytes.
    pub config_content: String,
    /// `roles/<role>/omp-sessions` — the `--session-dir` value, mode 0700.
    pub sessions: PathBuf,
    /// `roles/<role>/omp-agent` — isolated `PI_CODING_AGENT_DIR`, mode 0700.
    /// Each role gets its own SQLite stores (`agent.db`, `history.db`) so
    /// concurrent omp roles on hub or remote workers never hit
    /// `SQLiteError: database is locked`.
    pub agent_dir: PathBuf,
    /// Explicit shared home from `stage_env["HOME"]`; `None` on a machine role
    /// (or when unset) so [`prepare_with`] asks `driver.home_dir()` to link
    /// `~/.omp/agent/models.yml` when present.
    pub shared_home: Option<PathBuf>,
    /// `<studio>/roles/<role>/omp-signals.jsonl` — written mode `0600`.
    pub signals: PathBuf,
    /// `<studio>/roles/<role>/omp-hook.sh` — written mode `0700`.
    pub hook: PathBuf,
    /// Shell hook script bytes (from `pi_hook::script_omp*`).
    pub hook_content: String,
    /// `<studio>/roles/<role>/omp-guard.js` — written mode `0600`.
    pub guard: PathBuf,
    /// Fail-closed ESM extension bytes (from `omp_guard::guard_script`).
    pub guard_content: String,
}

/// Write the overlay, guard, hook, signals, session tree, and isolated agent
/// directory before `terminal.run`. A failure is the caller's attention:
/// without them the role would run unguarded.
#[cfg(test)]
pub(crate) fn prepare(prep: &OmpPrep) -> Result<bool, String> {
    prepare_with(&crate::driver::LocalDriver::new(), prep)
}

/// [`prepare`] through a [`crate::driver::MachineDriver`], so hub and remote
/// machine roles share the exact same isolated setup and file modes.
pub(crate) fn prepare_with(
    driver: &dyn crate::driver::MachineDriver,
    prep: &OmpPrep,
) -> Result<bool, String> {
    let io = |what: &'static str| move |e: std::io::Error| format!("{what}: {e}");
    if let Some(parent) = prep.config.parent() {
        driver
            .create_dir_all(parent)
            .map_err(io("omp-config.yml dirs"))?;
    }
    driver
        .create_dir_all(&prep.sessions)
        .map_err(io("omp-sessions"))?;
    driver
        .set_dir_mode(&prep.sessions, 0o700)
        .map_err(io("omp-sessions mode"))?;
    driver
        .create_dir_all(&prep.agent_dir)
        .map_err(io("omp-agent"))?;
    driver
        .set_dir_mode(&prep.agent_dir, 0o700)
        .map_err(io("omp-agent mode"))?;
    if let Some(role_dir) = prep
        .agent_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        let tmp_dir = role_dir.join("tmp");
        driver.create_dir_all(&tmp_dir).map_err(io("omp tmp"))?;
        driver
            .set_dir_mode(&tmp_dir, 0o700)
            .map_err(io("omp tmp mode"))?;
    }
    driver
        .write_file_mode(
            &prep.agent_dir.join("config.yml"),
            b"setupVersion: 3\n",
            0o600,
        )
        .map_err(io("omp-agent config.yml"))?;
    let home = match &prep.shared_home {
        Some(home) => Some(home.clone()),
        None => driver.home_dir().ok(),
    };
    if let Some(home) = home {
        let shared_models = home.join(".omp").join("agent").join("models.yml");
        driver
            .link_file_if_exists(&shared_models, &prep.agent_dir.join("models.yml"))
            .map_err(io("omp-agent models.yml"))?;
    }
    driver
        .write_file_mode(&prep.config, prep.config_content.as_bytes(), 0o600)
        .map_err(io("omp-config.yml"))?;
    driver
        .write_file_mode(&prep.signals, b"", 0o600)
        .map_err(io("omp-signals.jsonl"))?;
    driver
        .write_file_mode(&prep.hook, prep.hook_content.as_bytes(), 0o700)
        .map_err(io("omp-hook.sh"))?;
    driver
        .write_file_mode(&prep.guard, prep.guard_content.as_bytes(), 0o600)
        .map_err(io("omp-guard.js"))?;
    Ok(false)
}

/// The uuid suffix of one session file name `<ts>_<uuid>.jsonl`.
pub(crate) fn session_uuid(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".jsonl")?;
    let (_, uuid) = stem.split_once('_')?;
    (!uuid.is_empty() && !uuid.contains('_')).then_some(uuid)
}

/// Fallback session discovery for legacy omp terminals without `--session-id`
/// in argv: the newest `*_<uuid>.jsonl` anywhere under the role's private
/// session tree, born at or after the launch, skipping ids another role claims.
pub fn session_at(
    sessions_root: &Path,
    started_ms: u64,
    taken: &std::collections::BTreeSet<String>,
) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    let mut stack = vec![sessions_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(uuid) = session_uuid(name) else {
                continue;
            };
            if taken.contains(uuid) {
                continue;
            }
            let Ok(md) = std::fs::metadata(&path) else {
                continue;
            };
            let Ok(t) = md.created().or_else(|_| md.modified()) else {
                continue;
            };
            let ms = t
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            if super::predates_start(ms, started_ms) {
                continue;
            }
            if best.as_ref().is_none_or(|(b, _)| ms > *b) {
                best = Some((ms, uuid.to_string()));
            }
        }
    }
    best.map(|(_, id)| id)
}

pub fn plan(identity: &ActorIdentity, ctx: &LaunchCtx) -> Result<Launch, PlanError> {
    let profile = Profile::parse(&identity.permission_profile)?;
    let readonly = profile.is_readonly();
    let thinking = thinking(identity.effort.as_deref())?;

    let role_dir = Path::new(ctx.studio_dir).join("roles").join(ctx.role);
    let config = role_dir.join("omp-config.yml");
    let sessions = role_dir.join("omp-sessions");
    let agent_dir = role_dir.join("omp-agent");
    let signals = role_dir.join("omp-signals.jsonl");
    let hook = role_dir.join("omp-hook.sh");
    let guard = role_dir.join("omp-guard.js");

    let shared_home = if ctx.machine {
        None
    } else {
        ctx.stage_env
            .get("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
    };

    let allowed = allow_commands_for(ctx.role, ctx.checks, readonly);
    let spec = super::cline_hook::Spec {
        worktree: ctx.cwd,
        signals: &signals,
        allowed: &allowed,
        role: ctx.role,
    };
    let hook_content = if readonly {
        super::pi_hook::script_omp_readonly(&spec)
    } else {
        super::pi_hook::script_omp(&spec)
    };
    let read_roots = super::pi::guard_read_roots(ctx);
    let guard_content = super::omp_guard::guard_script(&hook, Path::new(ctx.cwd), &read_roots);
    let compact_tokens = super::compact_tokens_for(ctx);
    let config_content = config_yaml(readonly, compact_tokens);

    let mut env = BTreeMap::new();
    // Inside an hc terminal the login keyring is locked and `Bun.secrets` opens
    // a libsecret Prompt that nobody answers, so startup sits in
    // `discoverAuthStorage` forever. An unreachable bus makes the credential
    // store skip the vault and keep its rows plain; provider keys live in
    // `models.yml` or env vars.
    env.insert(
        "DBUS_SESSION_BUS_ADDRESS".into(),
        "unix:path=/nonexistent".into(),
    );
    env.insert(
        "PI_CODING_AGENT_DIR".into(),
        agent_dir.to_string_lossy().into_owned(),
    );
    env.insert(
        "TMPDIR".into(),
        role_dir.join("tmp").to_string_lossy().into_owned(),
    );

    let mut argv: Vec<String> = vec![
        "omp".into(),
        "--model".into(),
        identity.model.clone(),
        "--config".into(),
        config.to_string_lossy().into_owned(),
        "--session-dir".into(),
        sessions.to_string_lossy().into_owned(),
    ];
    if let Some(effort) = thinking {
        argv.extend(["--thinking".into(), effort.into()]);
    }
    let session_id = match ctx.resume {
        Some(id) => {
            argv.extend(["--resume".into(), id.to_string()]);
            id.to_string()
        }
        None => {
            let id = super::uuid_v4();
            argv.extend(["--session-id".into(), id.clone()]);
            id
        }
    };
    argv.extend([
        "--tools".into(),
        tools_csv(readonly).into(),
        "--no-extensions".into(),
        "-e".into(),
        guard.to_string_lossy().into_owned(),
        "--no-skills".into(),
        "--no-lsp".into(),
        "--no-title".into(),
        "--no-rules".into(),
    ]);
    if let Some(p) = ctx.prompt.filter(|p| !p.is_empty()) {
        if p.starts_with(['@', '-']) {
            argv.push(format!(" {p}"));
        } else {
            argv.push(p.into());
        }
    }

    Ok(Launch {
        argv,
        env,
        session: Session::Chosen(session_id),
        hooks: None,
        prep: Some(Prep::Omp(OmpPrep {
            readonly,
            config,
            config_content,
            sessions,
            agent_dir,
            shared_home,
            signals,
            hook,
            hook_content,
            guard,
            guard_content,
        })),
    })
}
