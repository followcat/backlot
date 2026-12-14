//! Git work-area containment, `GIT_CONFIG_*` checks, `real_git` probing,
//! and plain alias word-splitting for the outward git guard.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use hc_proto::exec::ExecParams;

use crate::cli::Env;
use crate::guard::find_real_binary;
use crate::remote_git::ExecBridge;

/// Pluggable git runner used when inspecting a remote machine studio's repo
/// through `machine.exec{on}` (B4 slice 7).
pub(crate) type GitExecFn = dyn Fn(&[&str], &Path) -> Option<(i32, String, String)> + Send + Sync;

thread_local! {
    static GIT_OVERRIDE: RefCell<Option<Arc<GitExecFn>>> = const { RefCell::new(None) };
}

/// True while running inside [`with_git_override`].
pub(crate) fn has_git_override() -> bool {
    GIT_OVERRIDE.with(|cell| cell.borrow().is_some())
}

/// Scope `runner` over [`run_real_git`] on the current thread until the
/// closure finishes (restoring any prior override on unwind).
pub(crate) fn with_git_override<R>(runner: Arc<GitExecFn>, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<Arc<GitExecFn>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let prev = self.0.take();
            GIT_OVERRIDE.with(|cell| *cell.borrow_mut() = prev);
        }
    }
    let prev = GIT_OVERRIDE.with(|cell| cell.borrow_mut().replace(runner));
    let _reset = Reset(prev);
    f()
}

/// Build a [`GitExecFn`] that executes `git <args>` on `machine` with `cwd`
/// via `machine.exec{on}`.
pub(crate) fn machine_git_override(exec: ExecBridge, machine: String) -> Arc<GitExecFn> {
    Arc::new(move |args: &[&str], cwd: &Path| {
        let mut argv = Vec::with_capacity(args.len() + 1);
        argv.push("git".to_string());
        argv.extend(args.iter().map(|s| (*s).to_string()));
        let res = (exec)(ExecParams {
            on: Some(machine.clone()),
            argv,
            cwd: Some(cwd.to_string_lossy().into_owned()),
            timeout: Some(crate::remote_git::git_timeout_secs()),
            ..Default::default()
        })
        .ok()?;
        if res.timed_out {
            return None;
        }
        Some((
            res.code.unwrap_or(-1),
            res.stdout_text().unwrap_or_default(),
            res.stderr_text().unwrap_or_default(),
        ))
    })
}

/// Normalize `target` against `base`, resolving symlinks component-by-component
/// (including dangling symlinks) via [`crate::readonly_path::resolve_path`].
pub(crate) fn normalize_resolve(base: &Path, target: &Path) -> PathBuf {
    let abs = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    };
    if abs.is_absolute() {
        return crate::readonly_path::resolve_path(&abs)
            .unwrap_or_else(|_| PathBuf::from("/__unresolvable_path__"));
    }
    let mut stack: Vec<std::ffi::OsString> = Vec::new();
    let mut prefix: Option<PathBuf> = None;
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => prefix = Some(PathBuf::from(p.as_os_str())),
            Component::RootDir => {
                stack.clear();
                prefix = Some(prefix.take().unwrap_or_else(|| PathBuf::from("/")));
            }
            Component::CurDir => {}
            Component::ParentDir => {
                stack.pop();
            }
            Component::Normal(s) => stack.push(s.to_os_string()),
        }
    }
    let mut clean = prefix.unwrap_or_else(|| PathBuf::from("/"));
    for s in &stack {
        clean.push(s);
    }
    crate::readonly_path::resolve_path(&clean)
        .unwrap_or_else(|_| PathBuf::from("/__unresolvable_path__"))
}

pub(crate) fn path_inside(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| path == r || path.starts_with(r))
}

/// Apply `-C` directories to `cwd`.
pub(crate) fn effective_cwd(cwd: &Path, c_dirs: &[String]) -> PathBuf {
    let mut cur = cwd.to_path_buf();
    for d in c_dirs {
        let p = Path::new(d);
        cur = if p.is_absolute() {
            p.to_path_buf()
        } else {
            cur.join(p)
        };
    }
    cur
}

/// Build an isolated env map for internal `real_git` probes from `env`.
pub(crate) fn git_probe_env(env: &Env, role_dir: Option<&Path>) -> BTreeMap<String, String> {
    let mut vars = env.vars.clone();
    let shim_bin = role_dir.map(|r| r.join("bin"));
    let path = env
        .get("PATH")
        .map(String::from)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let filtered: Vec<&str> = path
        .split(':')
        .filter(|e| !e.is_empty())
        .filter(|e| {
            let p = Path::new(e);
            shim_bin.as_deref().is_none_or(|sb| p != sb)
        })
        .collect();
    vars.insert("PATH".into(), filtered.join(":"));
    vars
}

/// Run real `git` in `cwd` using `env_map` (ignoring PATH shims).
///
/// Fails closed when `cwd` is missing: a probe never falls back to the
/// guard's own directory, which would answer for the stage's repository
/// instead of the requested target.
pub(crate) fn run_real_git(
    args: &[&str],
    cwd: &Path,
    env: &Env,
    role_dir: Option<&Path>,
) -> Option<(i32, String, String)> {
    // A machine studio probes its remote checkout through the override; its
    // path need not exist on the hub. Local probes fail closed on a missing
    // cwd instead of answering for the guard's own directory.
    if let Some(runner) = GIT_OVERRIDE.with(|cell| cell.borrow().clone()) {
        return runner(args, cwd);
    }
    if !cwd.is_dir() {
        return None;
    }
    let shim_bin = role_dir.map(|r| r.join("bin"));
    let proc_path = std::env::var("PATH").ok();
    let bin = find_real_binary("git", env.get("PATH"), shim_bin.as_deref())
        .or_else(|| find_real_binary("git", proc_path.as_deref(), shim_bin.as_deref()))
        .unwrap_or_else(|| PathBuf::from("git"));
    let probe_env = git_probe_env(env, role_dir);
    let out = Command::new(bin)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(&probe_env)
        .output()
        .ok()?;
    Some((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

pub(crate) fn is_blocked_config_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "core.sshcommand"
            | "core.fsmonitor"
            | "core.pager"
            | "core.editor"
            | "core.askpass"
            | "core.gitproxy"
            | "diff.external"
            | "credential.helper"
            | "gpg.program"
            | "push.gpgsign"
            | "push.recursesubmodules"
            | "submodule.recurse"
            | "ssh.variant"
            | "include.path"
            | "extensions.worktreeconfig"
    ) || lower.starts_with("alias.")
        || lower.starts_with("pager.")
        || (lower.starts_with("includeif.") && lower.ends_with(".path"))
        || (lower.starts_with("diff.") && lower.ends_with(".textconv"))
        || (lower.starts_with("credential.") && lower.ends_with(".helper"))
        || (lower.starts_with("filter.")
            && (lower.ends_with(".clean")
                || lower.ends_with(".smudge")
                || lower.ends_with(".process")))
        || (lower.starts_with("protocol.") && lower.ends_with(".allow"))
        || (lower.starts_with("remote.")
            && (lower.ends_with(".push")
                || lower.ends_with(".pushurl")
                || lower.ends_with(".receivepack")
                || lower.ends_with(".uploadpack")
                || lower.ends_with(".mirror")))
        || (lower.starts_with("url.")
            && (lower.ends_with(".insteadof") || lower.ends_with(".pushinsteadof")))
}

/// Inspect a raw `key[=val]` git config assignment (which may contain `=` inside
/// subsection names) and return the blocked key if it matches `core.hooksPath`
/// or [`is_blocked_config_key`].
pub(crate) fn blocked_config_entry_key(entry: &str) -> Option<&str> {
    let trimmed = entry.trim();
    for (idx, b) in trimmed.bytes().enumerate() {
        if b == b'=' {
            let cand = trimmed[..idx].trim();
            if cand.eq_ignore_ascii_case("core.hooksPath") || is_blocked_config_key(cand) {
                return Some(cand);
            }
        }
    }
    if trimmed.eq_ignore_ascii_case("core.hooksPath") || is_blocked_config_key(trimmed) {
        return Some(trimmed);
    }
    None
}

/// Check `GIT_CONFIG_*` and execution-override env vars for blocked keys or tampered `core.hooksPath`.
pub(crate) fn check_git_config_env(
    env: &Env,
    eff_cwd: &Path,
    role_dir: Option<&Path>,
    _allowed_work: &[PathBuf],
) -> Result<(), String> {
    for var in ["GIT_SSH_COMMAND", "GIT_SSH", "GIT_SSH_VARIANT"] {
        if env.get(var).is_some_and(|v| !v.trim().is_empty()) {
            return Err(format!("git transport override ({var})"));
        }
    }
    for var in [
        "GIT_EXEC_PATH",
        "GIT_EXTERNAL_DIFF",
        "GIT_PAGER",
        "GIT_ASKPASS",
        "GIT_PROXY_COMMAND",
        "GIT_TEMPLATE_DIR",
    ] {
        if env.get(var).is_some_and(|v| !v.trim().is_empty()) {
            return Err(format!("git execution override ({var})"));
        }
    }
    if let Some(params) = env.get("GIT_CONFIG_PARAMETERS")
        && !params.trim().is_empty()
    {
        let Ok(entries) = split_plain_alias(params) else {
            return Err("malformed GIT_CONFIG_PARAMETERS".into());
        };
        for entry in &entries {
            if let Some(key) = blocked_config_entry_key(entry) {
                return Err(format!(
                    "git config override in GIT_CONFIG_PARAMETERS ({key})"
                ));
            }
        }
    }
    for var in ["GIT_CONFIG", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        if let Some(val) = env.get(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && trimmed != "/dev/null" {
                return Err(format!("git config file override ({var})"));
            }
        }
    }
    if let Some(cnt_raw) = env.get("GIT_CONFIG_COUNT") {
        let count: usize = cnt_raw
            .trim()
            .parse()
            .map_err(|_| "invalid GIT_CONFIG_COUNT".to_string())?;
        if count > env.vars.len() {
            return Err("invalid GIT_CONFIG_COUNT".into());
        }
        for i in 0..count {
            let Some(key) = env.get(&format!("GIT_CONFIG_KEY_{i}")) else {
                return Err(format!("missing GIT_CONFIG_KEY_{i}"));
            };
            let val = env.get(&format!("GIT_CONFIG_VALUE_{i}")).unwrap_or("");
            if key.trim().eq_ignore_ascii_case("core.hooksPath") {
                if let Some(rd) = role_dir {
                    let want = normalize_resolve(eff_cwd, &rd.join("git-hooks"));
                    let got = normalize_resolve(eff_cwd, Path::new(val));
                    if got != want {
                        return Err("git hooksPath tampered".into());
                    }
                }
            } else if is_blocked_config_key(key) {
                return Err(format!("git config override in GIT_CONFIG_* ({key})"));
            }
        }
    }
    Ok(())
}

/// Verify `core.hooksPath` and local/worktree push-related config integrity before push.
pub(crate) fn verify_hook_integrity(
    eff_cwd: &Path,
    env: &Env,
    role_dir: Option<&Path>,
) -> Result<(), String> {
    if let Some(rd) = role_dir {
        let hook_dir = rd.join("git-hooks");
        let want = normalize_resolve(eff_cwd, &hook_dir);
        let mut clean = Env {
            vars: env.vars.clone(),
        };
        clean.vars.insert("GIT_CONFIG_COUNT".into(), "0".into());
        clean.vars.remove("GIT_CONFIG_PARAMETERS");
        if let Some((0, local_hp, _)) = run_real_git(
            &["config", "--get", "core.hooksPath"],
            eff_cwd,
            &clean,
            role_dir,
        ) {
            let trimmed = local_hp.trim();
            if !trimmed.is_empty() && normalize_resolve(eff_cwd, Path::new(trimmed)) != want {
                return Err("git hooksPath tampered".into());
            }
        }
        if rd.join("bin/git").is_file() || hook_dir.is_dir() {
            if !hook_dir.join("pre-push").is_file() {
                return Err("git hooksPath tampered".into());
            }
            let Some((0, out, _)) = run_real_git(
                &["config", "--get", "core.hooksPath"],
                eff_cwd,
                env,
                role_dir,
            ) else {
                return Err("git hooksPath tampered".into());
            };
            if normalize_resolve(eff_cwd, Path::new(out.trim())) != want {
                return Err("git hooksPath tampered".into());
            }
        }
    }
    crate::guard_git_probe::check_local_push_config(
        eff_cwd,
        env,
        role_dir,
        "git local config tampered",
    )?;
    Ok(())
}

/// Shell-word split a plain (non-`!`) git alias value.
pub(crate) fn split_plain_alias(val: &str) -> Result<Vec<String>, ()> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    for c in val.chars() {
        if escape {
            escape = false;
            cur.push(c);
            has = true;
            continue;
        }
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur.push(c);
                has = true;
            }
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => escape = true,
                _ => {
                    cur.push(c);
                    has = true;
                }
            }
            continue;
        }
        match c {
            '\'' => {
                in_single = true;
                has = true;
            }
            '"' => {
                in_double = true;
                has = true;
            }
            '\\' => escape = true,
            c if c.is_whitespace() => {
                if has {
                    words.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            _ => {
                cur.push(c);
                has = true;
            }
        }
    }
    if escape || in_single || in_double {
        return Err(());
    }
    if has {
        words.push(cur);
    }
    Ok(words)
}
