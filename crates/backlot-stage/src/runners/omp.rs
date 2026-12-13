//! oh-my-pi (omp) v19.4.1, measured 2026-12-03 on a ClinePass
//! provider (`cline-pass/cline-pass/deepseek-v4.1-flash-1017`). The
//! interactive TUI is bare `omp`; the first prompt is positional.
//! `--config <file>` overlays a YAML config — the adapter writes one
//! per role carrying the permission policy. `--session-dir <dir>`
//! moves the session store, so each role gets its own tree and
//! post-launch discovery is a scan of that tree alone.
//!
//! The permission model (measured on 19.4.1 in the TUI): the overlay
//! runs `approvalMode: yolo` and restricts bash with ordered
//! `bash.patterns` — each allow rule is a `match`/`approval: allow`
//! prefix glob, and a trailing `match: "*"`/`approval: deny` refuses
//! everything else without a prompt. `always-ask` is NOT usable here:
//! it prompts for every exec-tier tool the overlay did not name, and
//! an unattended role then sits on the prompt. `eval` is denied on
//! purpose — it spawns shells outside `bash.patterns` — and `ask` is
//! denied because no one can answer it. A `readonly` role also denies
//! the write tools (`write`, `edit`, `apply_patch`, `ast_edit`) and
//! drops the actor's `git add`/`git commit` rules. The worktree is disposable
//! and bash is the dangerous surface; path confinement of writes
//! beyond the prompt's instruction is NOT yet enforced — a measured
//! follow-up.
//!
//! The id is omp's own: session files land as
//! `<ts>_<uuid>.jsonl` directly under `--session-dir` (measured on
//! 19.4.1; earlier trees nested them under a cwd slug). Discovery
//! scans the role's tree recursively for the newest such file and
//! takes the uuid. `--resume <uuid>` resumes and the positional
//! prompt is submitted on resume too (a code word was recalled), so
//! the stage carries the prompt on both fresh and resumed launches.

use std::path::{Path, PathBuf};

use backlot_model::ActorIdentity;
use backlot_model::event::CheckDecl;

use super::policy::RoleGrants;
use super::profile::Profile;

use super::{Launch, LaunchCtx, PlanError, Prep, Session};

/// The omp model ids measured through the ClinePass provider. omp
/// names a model `<provider>/<id>` and the provider's own model id is
/// already `cline-pass/<model>`, so every id carries the prefix twice.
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

/// The bash allow rules a role may run, as omp pattern entries — the
/// same semantic groups as the other renderers, in omp's `<cmd>*`
/// prefix-glob form. Each rule becomes a `match` prefix; the trailing
/// `*` deny is added by [`config_yaml`].
pub fn allow_patterns(role: &str, checks: &[CheckDecl], readonly: bool) -> Vec<String> {
    let profile = if readonly {
        Profile::Readonly
    } else {
        Profile::Standard
    };
    render_allow_patterns(&RoleGrants::for_role(role, checks, profile))
}

pub(crate) fn render_allow_patterns(grants: &RoleGrants) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |cmd: &str| {
        if !cmd.is_empty() && !cmd.contains(['\'', '\n', '"']) {
            let pat = format!("{cmd}*");
            if !out.contains(&pat) {
                out.push(pat);
            }
        }
    };
    if let Some(commands) = grants.hollywood {
        for cmd in commands {
            add(cmd);
        }
        return out;
    }
    if grants.backlot {
        add("backlot");
    }
    for cmd in &grants.read_only {
        add(cmd);
    }
    for cmd in &grants.actor_writes {
        add(cmd);
    }
    if let Some(merge) = grants.director_merge {
        add(merge);
    }
    for check in &grants.checks {
        add(check);
    }
    // omp's standard and worktree profiles are identical, so the
    // diagnostics are part of its single shape rather than a
    // worktree-only group.
    for cmd in grants.worktree_diagnostics {
        add(cmd);
    }
    out
}

/// The per-role `--config` overlay: yolo for the non-shell tools,
/// with a fail-closed bash allowlist (allows first, trailing
/// catch-all deny — measured: a denied command is refused with
/// `Blocked by bash pattern: *`, never a prompt). `eval` and `ask`
/// are denied: `eval` can spawn a shell outside `bash.patterns`, and
/// nobody can answer `ask` in an unattended role.
pub fn config_yaml(role: &str, checks: &[CheckDecl], readonly: bool) -> String {
    let denies = if readonly {
        "    eval: deny\n    ask: deny\n    write: deny\n    edit: deny\n    apply_patch: deny\n    ast_edit: deny\n"
    } else {
        "    eval: deny\n    ask: deny\n"
    };
    let mut yaml = format!(
        "tools:\n  approvalMode: yolo\n  approval:\n{denies}web_search:\n  enabled: false\nfetch:\n  enabled: false\nbash:\n  patterns:\n"
    );
    for pat in allow_patterns(role, checks, readonly) {
        yaml.push_str(&format!("    - match: \"{pat}\"\n      approval: allow\n"));
    }
    yaml.push_str("    - match: \"*\"\n      approval: deny\n");
    yaml
}

/// A role's private omp agent directory: omp's SQLite stores
/// (`agent.db`, `history.db`, …) do not tolerate two live TUI sessions
/// on one file — the second exits `SQLiteError: database is locked`
/// (measured on 19.4.1) — so each role gets its own, with the user's
/// shared `models.yml` symlinked in (it holds the provider key; one
/// copy, mode 0600).
#[derive(Debug, Clone, PartialEq)]
pub struct OmpAgentDir {
    /// `roles/<role>/omp-agent` — `PI_CODING_AGENT_DIR`.
    pub dir: PathBuf,
    /// `$HOME/.omp/agent/models.yml` — symlinked to `dir/models.yml`.
    pub shared_models: PathBuf,
}

/// The per-launch filesystem work: the role's config overlay, its
/// private session tree and its private agent directory.
#[derive(Debug, Clone, PartialEq)]
pub struct OmpPrep {
    /// `roles/<role>/omp-config.yml` — written mode 0600.
    pub config: PathBuf,
    /// The overlay's bytes.
    pub config_content: String,
    /// `roles/<role>/omp-sessions` — the `--session-dir` value.
    pub sessions: PathBuf,
    /// The private agent directory, when the stage knows the user's
    /// home. `None` keeps omp's shared `~/.omp/agent` (machine roles).
    pub agent: Option<OmpAgentDir>,
}

/// Write the overlay and create the session tree before
/// `terminal.run`. A failure is the caller's attention: without the
/// overlay the role would run unguarded.
#[cfg(test)]
pub(crate) fn prepare(prep: &OmpPrep) -> Result<bool, String> {
    prepare_with(&crate::driver::LocalDriver::new(), prep)
}

/// [`prepare`] through a driver, so a machine role's overlay and
/// session tree land on the machine (B4 slice 4).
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
        .write_file_mode(&prep.config, prep.config_content.as_bytes(), 0o600)
        .map_err(io("omp-config.yml"))?;
    driver
        .create_dir_all(&prep.sessions)
        .map_err(io("omp-sessions"))?;
    if let Some(agent) = &prep.agent {
        driver.create_dir_all(&agent.dir).map_err(io("omp-agent"))?;
        driver
            .write_file_mode(&agent.dir.join("config.yml"), b"setupVersion: 3\n", 0o600)
            .map_err(io("omp-agent config.yml"))?;
        driver
            .link_file(&agent.shared_models, &agent.dir.join("models.yml"))
            .map_err(io("omp-agent models.yml"))?;
    }
    Ok(false)
}

/// The uuid suffix of one session file name `<ts>_<uuid>.jsonl`.
pub(crate) fn session_uuid(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".jsonl")?;
    let (_, uuid) = stem.split_once('_')?;
    (!uuid.is_empty() && !uuid.contains('_')).then_some(uuid)
}

/// The session a fresh launch created: the newest `*_<uuid>.jsonl`
/// anywhere under the role's private session tree, born at or after
/// the launch, skipping ids another role claims. Recursive descent
/// keeps the cwd-slug layout question out of the adapter.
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
    let mut env = std::collections::BTreeMap::new();
    // omp's startup auth/model discovery hangs behind the inherited
    // HTTP proxy (measured on 19.4.1: `discoverAuthStorage` for
    // minutes; direct fetches work). Bypass it for every omp role.
    // Inside an hc terminal the login keyring is locked and
    // `Bun.secrets` opens a libsecret Prompt that nobody answers, so
    // startup sits in `discoverAuthStorage` forever (measured: the
    // session bus shows `/org/freedesktop/secrets/prompt/...` and no
    // further work). An unreachable bus makes the credential store
    // skip the vault and keep its rows plain, the same as a headless
    // host; the provider key already lives in `models.yml`.
    env.insert(
        "DBUS_SESSION_BUS_ADDRESS".into(),
        "unix:path=/nonexistent".into(),
    );
    let agent = if ctx.machine {
        None
    } else {
        ctx.stage_env
            .get("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| {
                let dir = role_dir.join("omp-agent");
                env.insert(
                    "PI_CODING_AGENT_DIR".into(),
                    dir.to_string_lossy().into_owned(),
                );
                OmpAgentDir {
                    dir,
                    shared_models: Path::new(home).join(".omp/agent/models.yml"),
                }
            })
    };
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
    if let Some(id) = ctx.resume {
        argv.extend(["--resume".into(), id.to_string()]);
    }
    if let Some(p) = ctx.prompt {
        argv.push(p.into());
    }
    Ok(Launch {
        argv,
        env,
        session: Session::PostLaunch,
        hooks: None,
        prep: Some(Prep::Omp(OmpPrep {
            config,
            config_content: config_yaml(ctx.role, ctx.checks, readonly),
            sessions,
            agent,
        })),
    })
}
