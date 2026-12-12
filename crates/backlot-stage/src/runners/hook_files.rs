//! Shared helpers for per-work-area hook files (`agy`, `cmd`, `devin`)
//! and git exclude / tracked-file guards.
//!
//! Each helper has a plain local form and a `*_with(driver, …)` form that
//! routes its `git` call and its `.git/info/exclude` read/write through
//! the [`MachineDriver`](crate::driver::MachineDriver) — the machine a
//! role's work area lives on (B4 slice 4). A hub studio's driver is the
//! [`LocalDriver`](crate::driver::LocalDriver), so its files and paths are
//! exactly as before.

use std::path::{Path, PathBuf};

use super::claude::{live_exe, sh_quote};
use super::splice::splice_member;
use crate::driver::MachineDriver;

fn default_backlot_exe() -> String {
    let raw = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("backlot"));
    live_exe(raw, |p| p.exists()).to_string_lossy().into_owned()
}

/// Build `<quoted backlot> hook --runner <runner> --file <quoted signals>`.
pub(crate) fn hook_command(runner: &str, signals: &Path) -> String {
    debug_assert!(
        !runner.is_empty() && runner.bytes().all(|b| b.is_ascii_alphanumeric()),
        "runner name must be alphanumeric: {runner}"
    );
    hook_command_bin(&default_backlot_exe(), runner, signals)
}

/// [`hook_command`] with an explicit `backlot` program — the machine's
/// for a machine role (B4 slice 4), the hub's as before.
pub(crate) fn hook_command_bin(backlot: &str, runner: &str, signals: &Path) -> String {
    format!(
        "{} hook --runner {runner} --file {}",
        sh_quote(backlot),
        sh_quote(&signals.to_string_lossy()),
    )
}

/// Build `<quoted backlot> hook --runner agy` with no `--file`, so a
/// shared `.agents/hooks.json` is role-independent and each agy role
/// routes signals via `BACKLOT_SIGNALS_FILE`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn agy_hook_command() -> String {
    agy_hook_command_bin(&default_backlot_exe())
}

/// [`agy_hook_command`] with an explicit `backlot` program — the
/// machine's for a machine role, the hub's as before.
pub(crate) fn agy_hook_command_bin(backlot: &str) -> String {
    format!("{} hook --runner agy", sh_quote(backlot))
}

/// Derive `<cwd>` when `file` lives two levels beneath it
/// (`.agents/hooks.json`, `.commandcode/settings.json`, `.devin/config.local.json`).
pub(crate) fn work_dir_of(file: &Path) -> &Path {
    file.parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
}

/// Return `true` when `rel` (relative to `cwd`) is tracked in `git` —
/// `git ls-files` on the machine a work-area studio lives on (B4 slice 4).
pub(crate) fn is_tracked_with(driver: &dyn MachineDriver, cwd: &Path, rel: &str) -> bool {
    let cwd_s = cwd.to_string_lossy();
    driver.git()(
        &["-C", &cwd_s, "ls-files", "--error-unmatch", "--", rel],
        ".",
    )
    .code
        == 0
}

/// Locate the repository's `info/exclude` file for `cwd`, through a
/// driver: the worktree `.git` file and its `commondir` are read through
/// the machine (B4 slice 4), so a machine work area's exclude file —
/// under the machine's repo — is found. `None` when `cwd` is not a
/// repository.
pub(crate) fn exclude_path_with(driver: &dyn MachineDriver, cwd: &Path) -> Option<PathBuf> {
    let dot = cwd.join(".git");
    // `git rev-parse --path-format=absolute --git-path info/exclude`
    // answers the right file for both a checkout (`.git/`) and a linked
    // worktree (whose common dir lives in the parent repo) in one call.
    let out = driver.git()(
        &[
            "-C",
            &cwd.to_string_lossy(),
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ],
        ".",
    );
    if out.code == 0 {
        let path = out.stdout.trim();
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    // Fallback: the file-system walk, reading the worktree `.git` file and
    // `commondir` through the driver so it works on the machine too. With
    // no `.git` at all, `cwd` is not a repository — no exclude file.
    let Ok(text) = driver.read_file(&dot) else {
        // A directory `.git/` (a plain checkout) — the manual path — or no
        // repository. Distinguish by the local `.git` when it is one.
        return dot.is_dir().then(|| dot.join("info").join("exclude"));
    };
    let line = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("gitdir:"))?
        .trim();
    let git = resolve_rel(cwd, line);
    if let Ok(common) = driver.read_file(&git.join("commondir"))
        && let Some(rel) = common.lines().find(|l| !l.trim().is_empty())
    {
        let root = resolve_rel(&git, rel.trim());
        return Some(root.join("info").join("exclude"));
    }
    Some(git.join("info").join("exclude"))
}

fn resolve_rel(base: &Path, rel: &str) -> PathBuf {
    let p = Path::new(rel);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

/// Append `entry` to `<git>/info/exclude` if not already present, the
/// file read and rewritten whole through the machine (B4 slice 4), so a
/// machine work area's exclude gains the entry there.
pub(crate) fn exclude_add_with(
    driver: &dyn MachineDriver,
    path: &Path,
    entry: &str,
) -> Result<(), String> {
    let existing = match driver.read_file(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let needle = entry.trim_start_matches('/');
    if existing
        .lines()
        .any(|l| l.trim().trim_start_matches('/') == needle)
    {
        return Ok(());
    }
    let mut body = existing.clone();
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(entry);
    body.push('\n');
    if let Some(parent) = path.parent() {
        driver
            .create_dir_all(parent)
            .map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    driver
        .write_file(path, body.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// If `was_new` is true and `cwd` is in a git repo, add `rel` to
/// `info/exclude`, through a driver, so the exclude edit lands on the
/// machine a work-area studio lives on (B4 slice 4).
pub(crate) fn maybe_exclude_new_with(
    driver: &dyn MachineDriver,
    cwd: &Path,
    was_new: bool,
    rel: &str,
) -> Result<(), String> {
    if !was_new {
        return Ok(());
    }
    let Some(ex) = exclude_path_with(driver, cwd) else {
        return Ok(());
    };
    exclude_add_with(driver, &ex, rel)
}

/// Build or byte-preservingly splice `<cwd>/.agents/hooks.json`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn agy_hooks_content(existing: Option<&[u8]>) -> Vec<u8> {
    agy_hooks_content_bin(existing, &agy_hook_command())
}

/// [`agy_hooks_content`] with an explicit hook command — the machine's
/// `backlot` for a machine role (B4 slice 4).
pub(crate) fn agy_hooks_content_bin(existing: Option<&[u8]>, cmd: &str) -> Vec<u8> {
    let cmd = cmd.to_string();
    // The PreToolUse fallback must fail closed: an empty or failed hook
    // must not become an allow. A direct `allow` here would let a missing
    // or broken `backlot` skip the guard entirely, so the shell fallback
    // emits an explicit deny instead.
    let pre_tool_cmd = format!(
        r#"{cmd} || printf '{{"decision":"deny","reason":"refused by backlot: the guard hook did not run; ask the person"}}\n'"#
    );
    let hook = serde_json::json!({
        "type": "command",
        "command": cmd,
        "timeout": 5,
    });
    let pre_tool_hook = serde_json::json!({
        "type": "command",
        "command": pre_tool_cmd,
        "timeout": 5,
    });
    let flat = serde_json::json!([hook]);
    let pre_tool_group = serde_json::json!([{
        "matcher": "",
        "hooks": [pre_tool_hook],
    }]);
    let post_tool_group = serde_json::json!([{
        "matcher": "",
        "hooks": [hook],
    }]);
    let entry = serde_json::json!({
        "SessionStart": flat,
        "PreInvocation": flat,
        "PreToolUse": pre_tool_group,
        "PostToolUse": post_tool_group,
        "PostInvocation": flat,
        "Stop": flat,
    });
    let serialized = serde_json::to_string(&entry).unwrap_or_default();
    let fresh = || format!("{{\"backlot\":{serialized}}}\n").into_bytes();
    let Some(text) = existing.and_then(|b| std::str::from_utf8(b).ok()) else {
        return fresh();
    };
    match splice_member(text.trim(), "backlot", &serialized) {
        Some(spliced) => format!("{spliced}\n").into_bytes(),
        None => fresh(),
    }
}

fn is_backlot_hook_group(item: &serde_json::Value) -> bool {
    item.get("hooks")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|h| {
                h.get("command")
                    .and_then(|v| v.as_str())
                    .is_some_and(|c| c.contains(" hook --runner ") || c.contains(" hook --file "))
            })
        })
}

/// Build the serialized `"hooks"` object value preserving non-backlot
/// event matchers and stripping stale backlot hook groups.
pub(crate) fn hooks_member_json(
    existing_text: Option<&str>,
    events: &[&str],
    with_empty_matcher: bool,
    runner: &str,
    signals: &Path,
) -> String {
    hooks_member_json_bin(
        existing_text,
        events,
        with_empty_matcher,
        &hook_command(runner, signals),
    )
}

/// [`hooks_member_json`] with an explicit hook command — the machine's
/// `backlot` for a machine role (B4 slice 4).
pub(crate) fn hooks_member_json_bin(
    existing_text: Option<&str>,
    events: &[&str],
    with_empty_matcher: bool,
    cmd: &str,
) -> String {
    let mut map = existing_text
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .and_then(|v| v.get("hooks").and_then(|h| h.as_object()).cloned())
        .unwrap_or_default();

    let hook = serde_json::json!({
        "type": "command",
        "command": cmd,
        "timeout": 5,
    });
    let new_group = if with_empty_matcher {
        serde_json::json!({
            "matcher": "",
            "hooks": [hook],
        })
    } else {
        serde_json::json!({
            "hooks": [hook],
        })
    };

    for &event in events {
        let mut kept: Vec<serde_json::Value> = map
            .get(event)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|item| !is_backlot_hook_group(item))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        kept.push(new_group.clone());
        map.insert(event.to_string(), serde_json::Value::Array(kept));
    }

    serde_json::to_string(&serde_json::Value::Object(map)).unwrap_or_default()
}

fn is_backlot_hook(item: &serde_json::Value) -> bool {
    item.get("command")
        .and_then(|v| v.as_str())
        .is_some_and(|c| c.contains(" hook --runner ") || c.contains(" hook --file "))
}

/// Build or splice cursor's native `<cwd>/.cursor/hooks.json`. Cursor
/// takes flat hook entries (no Claude matcher group); only the shell
/// gate is wired, because the read-only classifier answers shell commands.
pub(crate) fn cursor_hooks_content(existing: Option<&[u8]>, signals: &Path) -> Vec<u8> {
    cursor_hooks_content_bin(existing, &hook_command("cursor", signals))
}

/// [`cursor_hooks_content`] with an explicit hook command — the machine's
/// `backlot` for a machine role (B4 slice 4).
pub(crate) fn cursor_hooks_content_bin(existing: Option<&[u8]>, cmd: &str) -> Vec<u8> {
    let hook = serde_json::json!({
        "type": "command",
        "command": cmd,
        "timeout": 5,
    });
    let mut hooks = existing
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .and_then(|v| v.get("hooks").and_then(|h| h.as_object()).cloned())
        .unwrap_or_default();
    let mut entries: Vec<serde_json::Value> = hooks
        .get("beforeShellExecution")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|h| !is_backlot_hook(h))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    entries.push(hook);
    hooks.insert(
        "beforeShellExecution".into(),
        serde_json::Value::Array(entries),
    );
    let hooks_json = serde_json::to_string(&serde_json::Value::Object(hooks)).unwrap_or_default();
    let fresh = || format!("{{\"version\":1,\"hooks\":{hooks_json}}}\n").into_bytes();
    let Some(text) = existing.and_then(|b| std::str::from_utf8(b).ok()) else {
        return fresh();
    };
    match splice_member(text.trim(), "hooks", &hooks_json) {
        Some(spliced) => format!("{spliced}\n").into_bytes(),
        None => fresh(),
    }
}
