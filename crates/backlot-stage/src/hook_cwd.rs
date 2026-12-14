//! Provenance for the working directory a runner hook payload proves.
//!
//! One resolver serves every runner wire format: a tool-call `cwd` wins
//! over the enclosing session `cwd`, a relative tool-call `cwd` resolves
//! against an absolute session `cwd`, and a payload with no `cwd` only
//! proves `<workspace>` when the hook itself was launched from the
//! project's `<workspace>/.agents` directory that carries `hooks.json`.
//! Anything else is [`HookCwd::Unproven`] and cwd-sensitive rules must
//! refuse instead of trusting the hook subprocess's ambient directory.

use std::path::{Path, PathBuf};

/// The refusal reason every runner's fail-closed path carries when a
/// payload proves no working directory.
pub(crate) const CWD_UNPROVEN_REASON: &str = "refused by backlot: the hook payload does not prove a working directory, so this cwd-sensitive command is refused; re-run from the workspace directory";

/// The effective working directory of one hook tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HookCwd {
    /// An absolute directory proven by the payload or by the project's
    /// `.agents/hooks.json` launcher.
    Proven(PathBuf),
    /// Nothing proves where the tool call would run.
    Unproven,
}

impl HookCwd {
    pub(crate) fn as_proven(&self) -> Option<&Path> {
        match self {
            HookCwd::Proven(path) => Some(path),
            HookCwd::Unproven => None,
        }
    }
}

fn field<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn tool_payload_cwd(payload: &serde_json::Value) -> Option<&str> {
    payload
        .get("tool_input")
        .or_else(|| payload.get("toolInput"))
        .and_then(|input| {
            field(input, "cwd")
                .or_else(|| field(input, "Cwd"))
                .or_else(|| field(input, "workingDirectory"))
                .or_else(|| field(input, "WorkingDirectory"))
        })
        .or_else(|| {
            payload
                .get("toolCall")
                .and_then(|tc| tc.get("args"))
                .and_then(|args| {
                    field(args, "Cwd")
                        .or_else(|| field(args, "cwd"))
                        .or_else(|| field(args, "WorkingDirectory"))
                        .or_else(|| field(args, "workingDirectory"))
                })
        })
        .or_else(|| {
            // pi's `tool_call.input` and the camelCase spelling.
            payload
                .get("tool_call")
                .or_else(|| payload.get("toolCall"))
                .and_then(|tc| tc.get("input"))
                .and_then(|input| {
                    field(input, "cwd")
                        .or_else(|| field(input, "Cwd"))
                        .or_else(|| field(input, "workingDirectory"))
                        .or_else(|| field(input, "WorkingDirectory"))
                })
        })
}

fn session_payload_cwd(payload: &serde_json::Value) -> Option<&str> {
    field(payload, "cwd")
        .or_else(|| field(payload, "workingDirectory"))
        .or_else(|| field(payload, "workdir"))
}

/// The shell cwd a runner hook payload carries, across the payload
/// spellings backlot's runners use. Tool-call-scoped fields take
/// precedence over the enclosing workspace cwd. `None` means the
/// command's real directory cannot be proven.
pub(crate) fn payload_cwd(payload: &serde_json::Value) -> Option<&str> {
    tool_payload_cwd(payload).or_else(|| session_payload_cwd(payload))
}

/// Runners that launch project hooks from `<workspace>/.agents/hooks.json`
/// can invoke the hook subprocess with `cwd == <workspace>/.agents`. When
/// the payload carries no working directory, step back to `<workspace>` so
/// relative paths (such as `git -C <repo>`) resolve against the work area.
fn agents_hooks_parent(fallback: &Path) -> Option<PathBuf> {
    if !fallback.file_name().is_some_and(|n| n == ".agents")
        || !fallback.join("hooks.json").is_file()
    {
        return None;
    }
    fallback
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

fn proven(path: PathBuf) -> HookCwd {
    if path.is_absolute() {
        HookCwd::Proven(path)
    } else {
        HookCwd::Unproven
    }
}

/// Resolve the effective working directory for one hook payload. A
/// relative tool-call `cwd` is joined onto an absolute session `cwd`; a
/// missing payload `cwd` is only proven by the `.agents/hooks.json`
/// launcher, never by the hook's ambient directory.
pub(crate) fn effective_hook_cwd(payload: &serde_json::Value, fallback: &Path) -> HookCwd {
    let tool = tool_payload_cwd(payload)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let session = session_payload_cwd(payload)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (tool, session) {
        (Some(tool), Some(session)) if Path::new(tool).is_relative() => {
            proven(Path::new(session).join(tool))
        }
        (Some(tool), _) => proven(PathBuf::from(tool)),
        (None, Some(session)) => proven(PathBuf::from(session)),
        (None, None) => agents_hooks_parent(fallback)
            .map(proven)
            .unwrap_or(HookCwd::Unproven),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::json;

    use super::{HookCwd, effective_hook_cwd};
    use crate::test_support::TestDir;

    #[test]
    fn m07_empty_cwd_does_not_shadow_working_directory() {
        let top = json!({"cwd": "", "workingDirectory": "/outside"});
        assert_eq!(
            effective_hook_cwd(&top, Path::new("/fallback")),
            HookCwd::Proven(PathBuf::from("/outside"))
        );
        let whitespace = json!({"cwd": "   ", "workingDirectory": "/outside"});
        assert_eq!(
            effective_hook_cwd(&whitespace, Path::new("/fallback")),
            HookCwd::Proven(PathBuf::from("/outside"))
        );
        let tool_input = json!({
            "cwd": "/session",
            "tool_input": {"cwd": "", "workingDirectory": "/outside"}
        });
        assert_eq!(
            effective_hook_cwd(&tool_input, Path::new("/fallback")),
            HookCwd::Proven(PathBuf::from("/outside"))
        );
        let tool_call = json!({
            "toolCall": {"args": {"Cwd": "  ", "workingDirectory": "/outside"}}
        });
        assert_eq!(
            effective_hook_cwd(&tool_call, Path::new("/fallback")),
            HookCwd::Proven(PathBuf::from("/outside"))
        );
    }

    #[test]
    fn m07_relative_agents_hooks_fallback_stays_unproven() {
        let dir = TestDir::new("backlot-hook-cwd-m07");
        let abs_agents = dir.join("ws/.agents");
        fs::create_dir_all(&abs_agents).unwrap();
        fs::write(abs_agents.join("hooks.json"), "{}").unwrap();
        assert_eq!(
            effective_hook_cwd(&json!({}), &abs_agents),
            HookCwd::Proven(dir.join("ws"))
        );

        // Relative path whose parent is non-empty (`rel/.agents` -> parent `rel`)
        // must never be wrapped as `HookCwd::Proven` even if `hooks.json` existed.
        let rel_agents = Path::new("rel/.agents");
        assert_eq!(
            effective_hook_cwd(&json!({}), rel_agents),
            HookCwd::Unproven
        );
    }
}
