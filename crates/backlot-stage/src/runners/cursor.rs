//! cursor-agent 2026.11.05, measured in S11a. The runner assigns
//! the chat id, so the session is found after launch. Every role
//! runs isolated: `CURSOR_CONFIG_DIR`, `CURSOR_DATA_DIR` and
//! `CURSOR_SANDBOX_POLICY_DIR` point under
//! `roles/<role>/cursor/` in the studio state directory, so a role's
//! config, chats, trust and sandbox stay out of `~/.cursor` — only
//! the global `mcp.json` is still read (hard-coded path; every server
//! it names is disabled per role) and a daily empty
//! `.agent-data-cleanup-<date>` marker lands in its `projects/`.
//! `auth.json` — the login — does not
//! move with `CURSOR_CONFIG_DIR`, it reads `XDG_CONFIG_HOME`; a
//! stage env carrying it would log the role out, so that env is a
//! plan refusal. `XDG_CONFIG_HOME` itself is never set.
//!
//! The per-session files are written before every start and resume
//! ([`prepare`], driven from `Launch::prep`): the role's
//! `cli-config.json` `permissions` — `Shell(...)` rules, the
//! narrowest form the bundle's matcher takes — and
//! `data/projects/<slug>/mcp-disabled.json`, because the global
//! `~/.cursor/mcp.json` is read from a hard-coded path and holds
//! paid tools a role must never see. Directories are mode 700 and
//! every file the stage writes is mode 600 — the agent writes its
//! account `authInfo` into `cli-config.json`, so the studio state
//! directory is private and nothing read back from that file is
//! ever logged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use backlot_model::ActorIdentity;
use backlot_model::event::{CheckDecl, EventKind};
use backlot_model::state::actor_task;

use super::splice::splice_permissions;
use super::{Launch, LaunchCtx, PlanError, Prep, Session};

/// The stage env carries `XDG_CONFIG_HOME`: `auth.json` moves with
/// it, so the role would start logged out.
pub const XDG_CONFIG_HOME_SET: &str = "inherited XDG_CONFIG_HOME";
/// `prepare` could not do its work — the role does not start.
pub const CURSOR_PREP_FAILED: &str = "cursor prep failed";
/// `roles/<role>/cursor/` had a group or other permission bit; the
/// stage set it back to 700 — informational only.
pub const CURSOR_DIR_OPEN: &str = "cursor dir was open";

/// The models `cursor-agent --model` is offered: the headliners
/// `cursor-agent --list-models` printed for the measured account —
/// the depth is baked into the id (`-low`…`-max`, `-fast` twins),
/// so one variant per family stands in here. `auto` is a real id —
/// the runner's own default, first in its list. An id outside the
/// catalog still goes in as free text.
pub const MODELS: &[&str] = &[
    "auto",
    "composer-2.5",
    "gpt-5.3-codex",
    "gpt-5.3-codex-high",
    "gpt-5.6-sol-high",
    "gpt-5.5-medium",
    "gpt-5.2",
    "claude-opus-5-5-medium",
    "claude-opus-5-thinking-high",
    "claude-sonnet-5-thinking-high",
    "claude-sonnet-5-5-high",
    "claude-opus-4-8-high",
    "claude-4.6-sonnet-medium",
    "claude-fable-5-high",
    "claude-haiku-5-5-high",
    "grok-4.7-high",
    "cursor-grok-4.6-high",
    "cursor-grok-4.5-high",
    "gemini-4-neon-high",
    "gemini-4-carbon-high",
    "gemini-3.1-pro",
    "kimi-k3-high",
    "glm-5.2-high",
    "deepseek-v41-flash-1017-medium",
    "muse-spark-1.3-high",
];

/// The role's own cursor tree: `<studio>/roles/<role>/cursor`.
pub fn role_root(studio_dir: &str, role: &str) -> PathBuf {
    Path::new(studio_dir)
        .join("roles")
        .join(role)
        .join("cursor")
}

/// `<config>/chats/` — where the role's chat dirs live.
pub fn chats_root(role_root: &Path) -> PathBuf {
    role_root.join("config").join("chats")
}

/// cursor's project slug from `cursor-config/dist/paths.js` →
/// `workspace-paths.js` `r_`: non-alphanumeric runs collapse to one
/// `-`, leading and trailing `-` trimmed. The 83-char + sha256 cut
/// is `kL`, a different dir (worker state), not `projects/<slug>`.
pub fn slug(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut dash = true; // leading dashes are skipped, never emitted
    for c in path.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// The `permissions.allow` rules the role's `cli-config.json`
/// carries — `Shell(<cmd>)` matches the bare command and the
/// command with arguments (the bundle's matcher accepts
/// `cmd == pat || cmd starts with pat + ' ' || base matches`), so
/// one rule per command is the narrow form; unlike claude there is
/// no starred variant. The base is `backlot`, plus the shared
/// read-only set ([`super::READ_ONLY`]) for **every** role; an
/// actor adds `git add`/`git commit`, the director `git merge`. Only
/// `git branch`'s two listing forms are allowed — never the bare
/// family, whose prefix form would also reach `git branch -D` — and
/// both roles get every declared check's `run`. A `run` holding `()`
/// `,` `*?[]{}:` or `\` is not expressible — `,` splits rules, the
/// rest are glob or syntax characters — and is simply never
/// pre-allowed.
#[cfg(test)]
pub fn allow_rules(role: &str, checks: &[CheckDecl]) -> Vec<String> {
    allow_rules_for(role, checks, false, false, "")
}

pub(crate) fn allow_rules_for(
    role: &str,
    checks: &[CheckDecl],
    readonly: bool,
    worktree: bool,
    cwd: &str,
) -> Vec<String> {
    if role == "hollywood" {
        // D17a: exactly the overseer's set — anything else stops at
        // the prompt, which is the user's to answer.
        return [
            "backlot status",
            "backlot records",
            "backlot tell producer",
            "backlot progress",
            "backlot hollywood propose",
            "backlot hollywood report",
            "backlot hollywood withdraw",
            "backlot hollywood coach",
            "backlot studio new --dry-run",
            "backlot studio cast set --dry-run",
            // Read-only, compiled into the binary: the docs, no disk
            // search.
            "backlot guide",
        ]
        .iter()
        .map(|c| format!("Shell({c})"))
        .collect();
    }
    let mut rules = vec!["Shell(backlot)".to_string()];
    for cmd in super::native_read_only() {
        rules.push(format!("Shell({cmd})"));
    }
    if worktree {
        for cmd in super::WORKTREE_DIAGNOSTICS {
            rules.push(format!("Shell({cmd})"));
        }
        for cmd in super::worktree_scoped_commands(role, cwd, expressible) {
            rules.push(format!("Shell({cmd})"));
        }
    }
    let is_actor = actor_task(role).is_some();
    if is_actor && !readonly {
        for cmd in ["git add", "git commit"] {
            rules.push(format!("Shell({cmd})"));
        }
    }
    if role == "director" {
        rules.push("Shell(git merge)".to_string());
    }
    if is_actor || role == "director" {
        for check in checks {
            if expressible(&check.run) {
                rules.push(format!("Shell({})", check.run));
            }
        }
    }
    rules
}

/// Whether `run` survives a `Shell(<run>)` round trip: `(` `)` and
/// `,` are the rule syntax's own, `*?[]{}` are glob characters the
/// matcher would expand, `:` splits the command from an argument
/// pattern, and `\` is the escape — any of them would make the
/// written rule match more or less than the command.
fn expressible(run: &str) -> bool {
    !run.contains(['(', ')', ',', '*', '?', '[', ']', '{', '}', ':', '\\'])
}

/// What [`super::prepare`] writes for one cursor launch — computed
/// in `plan`, where paths are known, executed at launch time.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorPrep {
    /// `roles/<role>/cursor` — `config/`, `data/` and `sandbox/`
    /// are created under it, mode 700.
    pub root: PathBuf,
    /// The workdir's `slug` — `data/projects/<slug>/`.
    pub project: String,
    /// The `Shell(...)` rules for `config/cli-config.json`.
    pub allow: Vec<String>,
    /// The global `~/.cursor/mcp.json` — read for server names only.
    pub global_mcp: PathBuf,
    /// When true, add `Write(*)` and `Write(**)` to `permissions.deny`.
    pub readonly: bool,
    /// `<cwd>/.cursor/hooks.json` — cursor's native project hooks.
    pub hooks: PathBuf,
    /// `<studio>/roles/<role>/signals.jsonl`.
    pub signals: PathBuf,
}

/// The env the terminal gets — the three isolated roots. Never
/// `XDG_CONFIG_HOME`.
fn env(root: &Path) -> BTreeMap<String, String> {
    let v = |p: PathBuf| p.to_string_lossy().into_owned();
    BTreeMap::from([
        ("CURSOR_CONFIG_DIR".into(), v(root.join("config"))),
        ("CURSOR_DATA_DIR".into(), v(root.join("data"))),
        ("CURSOR_SANDBOX_POLICY_DIR".into(), v(root.join("sandbox"))),
    ])
}

pub fn plan(identity: &ActorIdentity, ctx: &LaunchCtx) -> Result<Launch, PlanError> {
    let (readonly, worktree) = match identity.permission_profile.as_str() {
        "standard" => (false, false),
        "worktree" => (false, true),
        "readonly" => (true, false),
        other => return Err(PlanError::profile(other)),
    };
    // An empty value is the XDG convention for unset — auth stays at
    // the default `~/.config`; only a real redirect moves it.
    if ctx
        .stage_env
        .get("XDG_CONFIG_HOME")
        .is_some_and(|v| !v.is_empty())
    {
        return Err(PlanError {
            reason: XDG_CONFIG_HOME_SET,
            detail: "the stage's environment carries XDG_CONFIG_HOME; cursor's auth.json \
                     moves with it and the role would start logged out — unset it in the \
                     stage's environment"
                .into(),
        });
    }
    let mut argv = vec!["cursor-agent".into()];
    if let Some(id) = ctx.resume {
        argv.extend(["--resume".into(), id.to_string()]);
    }
    argv.extend(["--trust".into(), "--model".into(), identity.model.clone()]);
    if let Some(p) = ctx.prompt {
        argv.push(p.into());
    }
    let root = role_root(ctx.studio_dir, ctx.role);
    let global_mcp = ctx
        .stage_env
        .get("HOME")
        .map(|h| Path::new(h).join(".cursor").join("mcp.json"))
        .unwrap_or_default();
    Ok(Launch {
        argv,
        env: env(&root),
        session: Session::PostLaunch,
        hooks: None,
        prep: Some(Prep::Cursor(CursorPrep {
            project: slug(ctx.cwd),
            root,
            allow: allow_rules_for(ctx.role, ctx.checks, readonly, worktree, ctx.cwd),
            global_mcp,
            readonly,
            hooks: Path::new(ctx.cwd).join(".cursor").join("hooks.json"),
            signals: Path::new(ctx.studio_dir)
                .join("roles")
                .join(ctx.role)
                .join("signals.jsonl"),
        })),
    })
}

/// Create `dir` mode 700 — existing dirs are chmodded back, so a
/// drifted mode heals on the next launch.
#[cfg(unix)]
fn dir700(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn dir700(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// The privacy boundary the role's whole tree hangs on: cursor's
/// own writes (`cli-config.json`, `chats/`, `projects/`) take the
/// process umask, so their modes are whatever the user's shell
/// leaves — only this root keeps them unreachable. `root` is
/// created or forced back to mode 700; `Ok(true)` reports it was
/// found open to group or other, for the caller's one attention.
#[cfg(unix)]
pub(crate) fn ensure_private(root: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let open = match root.metadata() {
        Ok(m) => m.permissions().mode() & 0o077 != 0,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    dir700(root)?;
    Ok(open)
}

#[cfg(not(unix))]
pub(crate) fn ensure_private(root: &Path) -> std::io::Result<bool> {
    dir700(root)?;
    Ok(false)
}

/// The one informational attention an open `roles/<role>/cursor/`
/// earns — the detail names the path's suffix only, never a file
/// below it.
pub(crate) fn dir_open_event(role: &str) -> EventKind {
    EventKind::AttentionRaised {
        role: role.into(),
        reason: CURSOR_DIR_OPEN.into(),
        detail: format!("roles/{role}/cursor"),
        needs_user: false,
        account: None,
        reset_at_ms: None,
    }
}

const READONLY_DENY: &[&str] = &["Write(*)", "Write(**)"];

/// The `permissions` value the file carries — the role's `allow`
/// rules and `deny` entries (empty unless `readonly` adds `Write(*)`/`Write(**)`).
fn permissions_value(allow: &[String], deny: &[&str]) -> serde_json::Value {
    serde_json::json!({"allow": allow, "deny": deny})
}

/// The file's content when none exists yet (or one exists that is
/// not a JSON object — a corrupt file is healed, not preserved):
/// the three required keys, matching what cursor writes itself.
fn minimal_config(allow: &[String], deny: &[&str]) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "version": 1,
        "editor": {"vimMode": false},
        "permissions": permissions_value(allow, deny),
    }))
    .unwrap_or_default()
        + "\n"
}

/// The JSON content `config/cli-config.json` holds after prepare.
#[cfg(test)]
pub(crate) fn config_content(existing: Option<&[u8]>, allow: &[String]) -> Vec<u8> {
    config_content_for(existing, allow, false)
}

fn config_content_for(existing: Option<&[u8]>, allow: &[String], readonly: bool) -> Vec<u8> {
    let deny: &[&str] = if readonly { READONLY_DENY } else { &[] };
    let value = serde_json::to_string(&permissions_value(allow, deny)).unwrap_or_default();
    if let Some(text) = existing.and_then(|b| std::str::from_utf8(b).ok()) {
        let text = text.trim();
        if let Some(spliced) = splice_permissions(text, &value) {
            return format!("{spliced}\n").into_bytes();
        }
    }
    minimal_config(allow, deny).into_bytes()
}

/// The server names the global `mcp.json` declares — keys of
/// `mcpServers` only, the values are never looked at.
fn mcp_server_names(global_mcp: &Path) -> Result<Vec<String>, String> {
    let text = match std::fs::read_to_string(global_mcp) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", global_mcp.display())),
    };
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", global_mcp.display()))?;
    Ok(v.get("mcpServers")
        .and_then(|m| m.as_object())
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default())
}

/// `prepare`'s work for one launch: the isolated tree, the
/// permissions file and the MCP-off list. Any failure is the
/// caller's attention — a role never starts half-configured. The
/// existing `cli-config.json` is spliced by byte range; its other
/// keys' contents — `authInfo` above all — are never parsed into
/// the process, logged or returned in an error. `Ok(true)` says
/// `prep.root` was found open to group or other and is now 700 —
/// the caller raises `CURSOR_DIR_OPEN` for it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn prepare(prep: &CursorPrep) -> Result<bool, String> {
    prepare_with(&crate::driver::LocalDriver::new(), prep)
}

/// [`prepare`] through a driver, so a machine role's cli-config, MCP-off
/// list and hooks land on the machine (B4 slice 4).
///
/// The file **contents** route through the driver, so a machine role's
/// settings reach its work area. The directory-mode enforcement
/// (`ensure_private`/`dir700`, 0700 on the role's cursor tree) does not:
/// `file.write` carries no mode and the sockets' privacy is a per-file
/// concern, so the mode-nudging and its `CURSOR_DIR_OPEN` attention stay
/// hub-only. On a machine this returns `Ok(false)` — no open-dir drift is
/// detected. A `// B4 slice 8` note marks where the machine's own install
/// makes the role tree private.
pub(crate) fn prepare_with(
    driver: &dyn crate::driver::MachineDriver,
    prep: &CursorPrep,
) -> Result<bool, String> {
    let io = |what: &'static str| move |e: std::io::Error| format!("{what}: {e}");
    let local = !driver.is_remote();
    let open = if local {
        ensure_private(&prep.root).map_err(io("cursor dirs"))?
    } else {
        // B4 slice 4: a machine role tree's 0700 modes are not settable
        // over `file.*`; the stage creates the dirs and leaves the modes
        // to the machine's own install (slice 8).
        driver
            .create_dir_all(&prep.root)
            .map_err(io("cursor dirs"))?;
        false
    };
    let config_dir = prep.root.join("config");
    let data_dir = prep.root.join("data");
    let project_dir = data_dir.join("projects").join(&prep.project);
    for dir in [
        &config_dir,
        &data_dir,
        &data_dir.join("projects"),
        &project_dir,
        &prep.root.join("sandbox"),
    ] {
        if local {
            dir700(dir).map_err(io("cursor dirs"))?;
        } else {
            driver.create_dir_all(dir).map_err(io("cursor dirs"))?;
        }
    }
    let cli_config = config_dir.join("cli-config.json");
    let existing = driver.read_file(&cli_config).ok().map(String::into_bytes);
    driver
        .write_file_mode(
            &cli_config,
            &config_content_for(existing.as_deref(), &prep.allow, prep.readonly),
            0o600,
        )
        .map_err(io("cli-config.json"))?;
    if prep.global_mcp.as_os_str().is_empty() {
        return Err("no HOME in the stage's environment — the global mcp.json is unknown".into());
    }
    let names = mcp_server_names(&prep.global_mcp)?;
    let disabled = serde_json::to_string(&names).unwrap_or_default() + "\n";
    driver
        .write_file_mode(
            &project_dir.join("mcp-disabled.json"),
            disabled.as_bytes(),
            0o600,
        )
        .map_err(io("mcp-disabled.json"))?;
    const REL: &str = ".cursor/hooks.json";
    let cwd = super::hook_files::work_dir_of(&prep.hooks);
    if super::hook_files::is_tracked_with(driver, cwd, REL) {
        return Ok(open);
    }
    let was_new = driver.read_file(&prep.hooks).is_err();
    let hdir = prep.hooks.parent().unwrap_or_else(|| Path::new("."));
    driver
        .create_dir_all(hdir)
        .map_err(io("cursor hook dirs"))?;
    let existing_hooks = driver.read_file(&prep.hooks).ok().map(String::into_bytes);
    let hook_bytes =
        super::hook_files::cursor_hooks_content(existing_hooks.as_deref(), &prep.signals);
    driver
        .write_file_mode(&prep.hooks, &hook_bytes, 0o600)
        .map_err(io("hooks.json"))?;
    super::hook_files::maybe_exclude_new_with(driver, cwd, was_new, REL)?;
    Ok(open)
}

/// The newest chat a fresh launch could have created: a uuid dir
/// under `chats/` whose `meta.json`'s `createdAtMs` is at or after
/// `started_ms`, whose `cwd` is the role's and whose id is not
/// taken. `meta.json` is the authority for both timestamps — dir
/// mtimes move as the chat grows.
pub(crate) fn session_at(
    chats: &Path,
    cwd: &str,
    started_ms: u64,
    taken: &BTreeSet<String>,
) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    for hash_dir in fs_dirs(chats) {
        for chat in fs_dirs(&hash_dir) {
            let Some(id) = chat.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !is_uuid(id) || taken.contains(id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(chat.join("meta.json")) else {
                continue;
            };
            let Ok(meta) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let (Some(at), Some(chat_cwd)) = (meta["createdAtMs"].as_u64(), meta["cwd"].as_str())
            else {
                continue;
            };
            if at < started_ms || !same_dir(chat_cwd, cwd) {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(b, bid)| (at, id) > (*b, bid.as_str()))
            {
                best = Some((at, id.to_string()));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn same_dir(a: &str, b: &str) -> bool {
    a == b
        || std::fs::canonicalize(a)
            .ok()
            .zip(std::fs::canonicalize(b).ok())
            .is_some_and(|(x, y)| x == y)
}

/// The subdirectories of `dir`, in no guaranteed order.
fn fs_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// A `<uuid>` chat dir name: 8-4-4-4-12 lowercase-or-uppercase hex.
fn is_uuid(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
