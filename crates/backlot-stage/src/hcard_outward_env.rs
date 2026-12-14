//! Environment sanitization, bounded output tail/log helpers, and
//! `outward.completed` ledger recording for `CardAction::Outward`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use backlot_model::event::{EventKind, OutwardOutcome};
use backlot_model::{EventBy, NewEvent};

use crate::checkrun::LOG_CAP;
use crate::cli::Env;
use crate::guard_prep::strip_shim_dirs;
use crate::store::{self, Pending};

const TAIL_BYTES: usize = 2048;
const TAIL_LINES: usize = 30;

/// Minimal clean environment for `stage`-owned read-only git/gh inspection.
pub(crate) fn stage_probe_env() -> Env {
    let mut vars = BTreeMap::new();
    for k in [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "LC_ALL",
        "TERM",
        "TMPDIR",
        "SSH_AUTH_SOCK",
        "GH_TOKEN",
        "GITHUB_TOKEN",
    ] {
        if let Ok(v) = std::env::var(k) {
            vars.insert(k.into(), v);
        }
    }
    vars.insert("GIT_CONFIG_COUNT".into(), "0".into());
    vars.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    vars.insert("GH_PROMPT_DISABLED".into(), "1".into());
    Env { vars }
}

/// Environment variables stripped from `person_exec_env` so neither stage-level
/// nor inherited repo/transport overrides can hijack an approved outward run.
const STRIPPED_OUTWARD_VARS: &[&str] = &[
    "GH_REPO",
    "GH_HOST",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_SSH_VARIANT",
    "GIT_EXEC_PATH",
    "GIT_EXTERNAL_DIFF",
    "GIT_PAGER",
    "GIT_ASKPASS",
    "GIT_PROXY_COMMAND",
    "GIT_TEMPLATE_DIR",
    "GIT_TERMINAL_PROMPT",
    "GH_PROMPT_DISABLED",
];

/// Build the clean person environment used to spawn approved outward commands:
/// keeps the user's session/credential env, strips all `BACKLOT_*`,
/// `GIT_CONFIG_*`, and git/gh target/execution overrides, drops `<role>/bin`
/// and any backlot guard shim dir from `PATH`, and disables interactive prompts.
pub(crate) fn person_exec_env(
    stage_env: &BTreeMap<String, String>,
    role_bin: Option<&Path>,
) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(stage_env.len() + 2);
    for (k, v) in stage_env {
        if k.starts_with("BACKLOT_")
            || k.starts_with("GIT_CONFIG_")
            || STRIPPED_OUTWARD_VARS.contains(&k.as_str())
        {
            continue;
        }
        if k == "PATH" {
            out.push(("PATH".into(), strip_shim_dirs(v, role_bin)));
            continue;
        }
        out.push((k.clone(), v.clone()));
    }
    out.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    out.push(("GH_PROMPT_DISABLED".into(), "1".into()));
    out
}

/// Command-scope `GIT_CONFIG_*` defense-in-depth overrides for outward `git`
/// execution: neutralizes local `.git/hooks` (`core.hooksPath=/dev/null`) and
/// `core.fsmonitor=false` without clobbering legitimate user `~/.gitconfig`
/// credentials or SSH settings, plus optional `gh` credential fallback for
/// `https://github.com`.
pub(crate) fn git_outward_config_env(gh: Option<&Path>) -> Vec<(String, String)> {
    let mut entries: Vec<(&str, String)> = vec![
        ("core.hooksPath", "/dev/null".into()),
        ("core.fsmonitor", "false".into()),
    ];
    if let Some(gh) = gh {
        let quoted = format!("'{}'", gh.to_string_lossy().replace('\'', r"'\''"));
        entries.push((
            "credential.https://github.com.helper",
            format!("!{quoted} auth git-credential"),
        ));
    }
    let mut out = Vec::with_capacity(1 + entries.len() * 2);
    out.push(("GIT_CONFIG_COUNT".into(), entries.len().to_string()));
    for (idx, (key, val)) in entries.into_iter().enumerate() {
        out.push((format!("GIT_CONFIG_KEY_{idx}"), key.into()));
        out.push((format!("GIT_CONFIG_VALUE_{idx}"), val));
    }
    out
}

/// Remote `machine.exec` overlay env for an approved outward command.
/// `ExecParams.env` overlays key=value entries on top of the remote core's env
/// (it does not support unsetting variables, and empty `GIT_DIR`/`GIT_WORK_TREE`
/// /`GIT_SSH_COMMAND`/`GIT_CONFIG_GLOBAL` cause git to fail or skip `~/.gitconfig`),
/// so this neutralizes all empty-safe overrides (`GH_REPO`, `GH_HOST`,
/// `GIT_CONFIG`, `GIT_CONFIG_PARAMETERS`, `GIT_EXEC_PATH`) and pins command-scope
/// `GIT_CONFIG_COUNT` (`core.hooksPath=/dev/null`, `core.fsmonitor=false`).
pub(crate) fn remote_outward_exec_env(
    bin_name: &str,
    bound_host: Option<&str>,
) -> Vec<(String, String)> {
    let mut out = vec![
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GH_PROMPT_DISABLED".into(), "1".into()),
        ("GH_REPO".into(), String::new()),
        ("GIT_CONFIG".into(), String::new()),
        ("GIT_CONFIG_PARAMETERS".into(), String::new()),
        ("GIT_EXEC_PATH".into(), String::new()),
    ];
    if bin_name == "git" {
        out.extend(git_outward_config_env(None));
    } else {
        out.push(("GIT_CONFIG_COUNT".into(), "0".into()));
        let gh_host = match bound_host {
            Some(h) if !h.is_empty() && h != "github.com" => h.to_string(),
            _ => String::new(),
        };
        out.push(("GH_HOST".into(), gh_host));
    }
    out
}

/// An approved `git` command falls back to the person's `gh` login for
/// `https://github.com`: the helper comes after any configured one (a
/// credential cache that expired answers nothing, then `gh` does),
/// through git's command scope, so the person's git config never
/// changes. [`person_exec_env`] has stripped every inherited
/// `GIT_CONFIG_*`, so this is the only entry.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn github_credential_fallback(gh: &Path) -> Vec<(String, String)> {
    let quoted = format!("'{}'", gh.to_string_lossy().replace('\'', r"'\''"));
    vec![
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        (
            "GIT_CONFIG_KEY_0".into(),
            "credential.https://github.com.helper".into(),
        ),
        (
            "GIT_CONFIG_VALUE_0".into(),
            format!("!{quoted} auth git-credential"),
        ),
    ]
}

/// Cap completion tail to at most 30 lines and 2 KiB at a UTF-8 char boundary.
pub(crate) fn cap_tail(bytes: &[u8]) -> String {
    let lossy = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = lossy.lines().collect();
    let start = lines.len().saturating_sub(TAIL_LINES);
    let joined = lines[start..].join("\n");
    if joined.len() <= TAIL_BYTES {
        return joined;
    }
    let mut idx = joined.len() - TAIL_BYTES;
    while idx < joined.len() && !joined.is_char_boundary(idx) {
        idx += 1;
    }
    joined[idx..].to_string()
}

pub(crate) fn write_outward_log(sdir: &Path, card: u64, output: &[u8]) -> Option<String> {
    let rel = format!("outward/c{card}.log");
    let path = sdir.join(&rel);
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return None;
    }
    let capped = &output[..output.len().min(LOG_CAP)];
    fs::write(&path, capped).ok().map(|()| rel)
}

pub(crate) fn try_record_outward_completed(
    sdir: &Path,
    card: u64,
    source_seq: u64,
    outcome: OutwardOutcome,
    exit_code: Option<i32>,
    output_tail: String,
    log_file: Option<String>,
) -> Result<(), String> {
    let kind = EventKind::OutwardCompleted {
        card,
        source_seq,
        outcome,
        exit_code,
        output_tail,
        log_file,
    };
    store::append(sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role("stage"), kind),
            files: Vec::new(),
        })
    })
    .map(|_| ())
    .map_err(|e| format!("outward.completed c{card} append failed in {}: {e:?}", sdir.display()))
}

pub(crate) fn record_outward_completed(
    sdir: &Path,
    card: u64,
    source_seq: u64,
    outcome: OutwardOutcome,
    exit_code: Option<i32>,
    output_tail: String,
    log_file: Option<String>,
) {
    if let Err(err) = try_record_outward_completed(
        sdir,
        card,
        source_seq,
        outcome,
        exit_code,
        output_tail,
        log_file,
    ) {
        crate::stagelog::stage_log!("{err}");
    }
}

pub(crate) fn finish_reason(outcome: OutwardOutcome, code: Option<i32>, tail: &str) -> String {
    let last_line = tail
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    match outcome {
        OutwardOutcome::TimedOut => "outward command timed out".into(),
        OutwardOutcome::Failed | OutwardOutcome::Denied | OutwardOutcome::Stale => {
            let prefix = match code {
                Some(c) => format!("exit {c}"),
                None => "outward command failed".into(),
            };
            if last_line.is_empty() {
                prefix
            } else {
                format!("{prefix}: {last_line}")
            }
        }
        OutwardOutcome::Succeeded => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::Command;

    use crate::test_support::TestDir;

    use super::{git_outward_config_env, person_exec_env, remote_outward_exec_env};

    #[test]
    fn m08_person_exec_env_strips_git_and_gh_override_vars() {
        let mut stage = BTreeMap::new();
        stage.insert("HOME".into(), "/home/person".into());
        stage.insert("SSH_AUTH_SOCK".into(), "/tmp/agent.sock".into());
        stage.insert("GH_TOKEN".into(), "tok".into());
        stage.insert("PATH".into(), "/role/bin:/usr/bin".into());
        for bad in [
            "BACKLOT_ROLE",
            "GH_REPO",
            "GH_HOST",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "GIT_SSH_VARIANT",
            "GIT_EXEC_PATH",
        ] {
            stage.insert(bad.into(), "evil".into());
        }
        let cleaned: BTreeMap<String, String> =
            person_exec_env(&stage, Some(Path::new("/role/bin")))
                .into_iter()
                .collect();
        assert_eq!(cleaned.get("HOME").map(String::as_str), Some("/home/person"));
        assert_eq!(
            cleaned.get("SSH_AUTH_SOCK").map(String::as_str),
            Some("/tmp/agent.sock")
        );
        assert_eq!(cleaned.get("GH_TOKEN").map(String::as_str), Some("tok"));
        assert_eq!(cleaned.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(
            cleaned.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert_eq!(
            cleaned.get("GH_PROMPT_DISABLED").map(String::as_str),
            Some("1")
        );
        for bad in [
            "BACKLOT_ROLE",
            "GH_REPO",
            "GH_HOST",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "GIT_SSH_VARIANT",
            "GIT_EXEC_PATH",
        ] {
            assert!(!cleaned.contains_key(bad), "must strip {bad}");
        }

        let rem_git: BTreeMap<String, String> =
            remote_outward_exec_env("git", Some("github.com"))
                .into_iter()
                .collect();
        assert_eq!(rem_git.get("GH_REPO").map(String::as_str), Some(""));
        assert_eq!(rem_git.get("GIT_CONFIG").map(String::as_str), Some(""));
        assert_eq!(
            rem_git.get("GIT_CONFIG_PARAMETERS").map(String::as_str),
            Some("")
        );
        assert_eq!(rem_git.get("GIT_EXEC_PATH").map(String::as_str), Some(""));
        assert_eq!(rem_git.get("GIT_CONFIG_COUNT").map(String::as_str), Some("2"));

        let rem_gh_public: BTreeMap<String, String> =
            remote_outward_exec_env("gh", Some("github.com"))
                .into_iter()
                .collect();
        assert_eq!(rem_gh_public.get("GH_HOST").map(String::as_str), Some(""));
        let rem_gh_ghe: BTreeMap<String, String> =
            remote_outward_exec_env("gh", Some("ghe.corp.example"))
                .into_iter()
                .collect();
        assert_eq!(
            rem_gh_ghe.get("GH_HOST").map(String::as_str),
            Some("ghe.corp.example")
        );
    }

    #[test]
    fn c11_git_outward_config_env_neutralizes_repo_pre_push_hook() {
        let dir = TestDir::new("backlot-c11-hook-env");
        let bare = dir.join("bare.git");
        let repo = dir.join("repo");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let run_git = |cwd: &Path, args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_AUTHOR_NAME", "Alice")
                .env("GIT_AUTHOR_EMAIL", "alice@example.com")
                .env("GIT_COMMITTER_NAME", "Alice")
                .env("GIT_COMMITTER_EMAIL", "alice@example.com")
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
        };
        run_git(&bare, &["init", "--bare", "-b", "main"]);
        run_git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("f"), "hi\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-m", "init"]);
        run_git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);

        let marker = dir.join("pwned");
        let hook = repo.join(".git/hooks/pre-push");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\nexit 0\n", marker.display())).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let out = Command::new("git")
            .args(["push", "origin", "main"])
            .current_dir(&repo)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", dir.path())
            .envs(git_outward_config_env(None))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "push failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!marker.exists(), "planted .git/hooks/pre-push must not run");
    }
}
