//! `backlot hook` — the command the per-session Claude settings
//! file points every hook event at (S9f). It reads the event's JSON
//! on stdin to the end and appends one JSON line to `--file`: the
//! fields the stage's signal read needs and nothing else — no
//! `transcript_path`, no `last_assistant_message`, no prompt text.
//!
//! It must never get in the runner's way: nothing on stdout for events
//! without a decision, exit 0 on every path — bad JSON, a missing
//! directory, a full disk, a closed stdin — and no network or hc call.
//! A best-effort recording failure is logged on stderr and never changes
//! the verdict. The append is one `write` of the line with `O_APPEND`,
//! the parent directory created if needed.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[path = "hook_status.rs"]
mod hook_status;
pub(crate) use hook_status::command_invokes_backlot_status;

/// The most one tool_input string keeps — char-boundary cut. Tried
/// smaller until the whole line fits `LINE_CAP`.
const STRING_CAP: usize = 2000;
/// The written line's hard cap.
pub(crate) const LINE_CAP: usize = 4096;
/// The most stdin is read — a hook payload is small.
pub(crate) const STDIN_CAP: u64 = 1 << 20;
/// Recording budget for an `agy` refusal (under the 2 s limit). The
/// verdict is decided synchronously; only the best-effort recording of
/// it waits this long.
const AGY_BUDGET: std::time::Duration = std::time::Duration::from_millis(1500);

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let eq = format!("{flag}=");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().map(String::as_str);
        }
        if let Some(v) = a.strip_prefix(&eq) {
            return Some(v);
        }
    }
    None
}

/// `hook --file <path>`: the `--file` value, or `None` — and a
/// missing one still exits 0, since a hook may not fail its runner.
pub(crate) fn file_arg(args: &[String]) -> Option<PathBuf> {
    flag_value(args, "--file").map(PathBuf::from)
}

pub(crate) fn worktree_arg(args: &[String]) -> Option<PathBuf> {
    flag_value(args, "--worktree").map(PathBuf::from)
}

fn runner_arg(args: &[String]) -> Option<&str> {
    flag_value(args, "--runner").or_else(|| {
        args.first()
            .map(String::as_str)
            .filter(|a| !a.starts_with('-'))
    })
}

fn event_arg(args: &[String]) -> Option<&str> {
    flag_value(args, "--event")
}

/// `s` cut to at most `cap` bytes on a char boundary.
pub(crate) fn cut(s: &str, cap: usize) -> &str {
    if s.len() <= cap {
        return s;
    }
    let mut e = cap;
    while !s.is_char_boundary(e) {
        e -= 1;
    }
    &s[..e]
}

fn field<'a>(payload: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    payload.get(key).and_then(|v| v.as_str())
}

/// The trimmed `tool_input` a `PermissionRequest` carries: Bash's
/// `command` and `description`, or the file tool's `file_path`.
/// Anything else — a tool input without these fields — records
/// nothing; the tool name still says what was asked.
fn tool_input(payload: &serde_json::Value, cap: usize) -> Option<serde_json::Value> {
    let input = payload.get("tool_input")?;
    let mut out = serde_json::Map::new();
    if let Some(command) = field(input, "command") {
        let clean = backlot_model::redact::redact_command(command);
        out.insert("command".into(), cut(&clean, cap).into());
        if let Some(description) = field(input, "description") {
            out.insert("description".into(), cut(description, cap).into());
        }
    } else if let Some(path) = field(input, "file_path").or_else(|| field(input, "path")) {
        out.insert("file_path".into(), cut(path, cap).into());
    }
    (!out.is_empty()).then(|| out.into())
}

pub(crate) use crate::hook_cwd::payload_cwd;

use crate::hook_cwd::{CWD_UNPROVEN_REASON, HookCwd, effective_hook_cwd};

/// One signal line for the payload: `ts_ms`, the `hook_event_name`
/// as `event`, `session_id`, agy's `invocation` number, the
/// notification type and StopFailure's error type when present, and
/// for a `PermissionRequest` the tool name plus a trimmed `tool_input`.
fn line_for(payload: &serde_json::Value, ts_ms: u64, cap: usize, is_status: bool) -> String {
    let mut obj = serde_json::Map::new();
    obj.insert("ts_ms".into(), ts_ms.into());
    let mut put = |key: &str, value: Option<&str>| {
        if let Some(v) = value {
            obj.insert(key.into(), cut(v, cap).into());
        }
    };
    put("event", field(payload, "hook_event_name"));
    put("session_id", field(payload, "session_id"));
    put("cwd", payload_cwd(payload));
    put("notification_type", field(payload, "notification_type"));
    // The real payload field is unverified (limits.md); read both
    // spellings.
    put(
        "error",
        field(payload, "error").or_else(|| field(payload, "error_type")),
    );
    if field(payload, "hook_event_name") == Some("PermissionRequest") {
        put("tool_name", field(payload, "tool_name"));
        if let Some(input) = tool_input(payload, cap) {
            obj.insert("tool_input".into(), input);
        }
    }
    if let Some(n) = payload.get("invocation").and_then(|v| v.as_u64()) {
        obj.insert("invocation".into(), n.into());
    }
    if is_status {
        obj.insert("is_status".into(), true.into());
    }
    let mut s = serde_json::to_string(&serde_json::Value::Object(obj)).unwrap_or_default();
    s.push('\n');
    s
}

/// One `write` of the line with `O_APPEND`, creating the parent
/// directory if needed; every failure is ignored.
pub(crate) fn append(path: &Path, line: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write(line.as_bytes());
    }
}

fn normalize_payload(runner: Option<&str>, payload: &serde_json::Value) -> serde_json::Value {
    if runner != Some("agy") {
        return payload.clone();
    }
    let mut obj = serde_json::Map::new();
    let raw_ev = field(payload, "hookEventName").or_else(|| field(payload, "hook_event_name"));
    if let Some(ev) = raw_ev {
        let mapped = match ev {
            "PreInvocation" => "UserPromptSubmit",
            "PostInvocation" => "Stop",
            other => other,
        };
        obj.insert("hook_event_name".into(), mapped.into());
    }
    // agy restarts `invocationNum` at 0 for each message it is given and
    // counts up once per model call, so 0 marks a real turn (metrics).
    if let Some(n) = payload.get("invocationNum").and_then(|v| v.as_u64()) {
        obj.insert("invocation".into(), n.into());
    }
    if raw_ev == Some("PreInvocation")
        && payload
            .get("invocationNum")
            .and_then(|v| v.as_u64())
            .is_none_or(|n| n == 0)
        && let Some(prompt) = field(payload, "lastUserInput")
    {
        obj.insert("prompt".into(), prompt.into());
    }
    if let Some(sid) = field(payload, "conversationId").or_else(|| field(payload, "session_id")) {
        obj.insert("session_id".into(), sid.into());
    }
    if let Some(cwd) = payload_cwd(payload) {
        obj.insert("cwd".into(), cwd.into());
    }
    if let Some(nt) = field(payload, "notification_type") {
        obj.insert("notification_type".into(), nt.into());
    }
    if let Some(err) = field(payload, "error")
        .or_else(|| field(payload, "error_type"))
        .filter(|s| !s.is_empty())
    {
        obj.insert("error".into(), err.into());
    }
    serde_json::Value::Object(obj)
}

fn agy_run_command_line(payload: &serde_json::Value) -> Option<&str> {
    let tc = payload.get("toolCall")?;
    if tc.get("name").and_then(|v| v.as_str()) != Some("run_command") {
        return None;
    }
    let args = tc.get("args")?;
    args.get("CommandLine")
        .or_else(|| args.get("commandLine"))
        .or_else(|| args.get("command"))
        .and_then(|v| v.as_str())
}

fn payload_invokes_backlot_status(
    runner: Option<&str>,
    raw: &serde_json::Value,
    normalized: &serde_json::Value,
) -> bool {
    let cmd = match field(normalized, "hook_event_name") {
        Some(ev @ ("PreToolUse" | "beforeShellExecution")) => {
            if runner == Some("agy") {
                agy_run_command_line(raw)
            } else if ev == "beforeShellExecution" {
                field(raw, "command").or_else(|| {
                    raw.get("tool_input")
                        .or_else(|| raw.get("toolInput"))
                        .and_then(|i| field(i, "command"))
                })
            } else {
                raw.get("tool_input")
                    .or_else(|| raw.get("toolInput"))
                    .and_then(|i| field(i, "command"))
            }
        }
        _ => return false,
    };
    cmd.is_some_and(command_invokes_backlot_status)
}

fn agy_deny_json(reason: &str) -> String {
    serde_json::to_string(&serde_json::json!({
        "decision": "deny",
        "reason": reason,
    }))
    .unwrap_or_else(|_| r#"{"decision":"deny","reason":"refused by backlot"}"#.into())
}

fn pre_tool_decision_json(decision: &str, reason: &str) -> String {
    serde_json::to_string(&serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        }
    }))
    .unwrap_or_else(|_| r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"refused by backlot"}}"#.into())
}

/// The deny an `agy` PreToolUse gets when the hook cannot read or parse
/// its payload, so no verdict can be computed. It must be an explicit
/// deny: an empty successful response allows the tool call in `agy`.
const AGY_UNDECIDABLE_REASON: &str = "refused by backlot: the guard hook could not read its input, so this command is refused; ask the person";

/// The deny a `claude`/`cmd` `PreToolUse` hook emits when stdin cannot be read,
/// exceeds `STDIN_CAP`, or is malformed JSON.
const PRE_TOOL_UNDECIDABLE_REASON: &str = "refused by backlot: the PreToolUse guard hook could not read or parse its input, so this tool call is refused";

fn write_pre_tool_deny(stdout: &mut impl Write, reason: &str) {
    let _ = writeln!(stdout, "{}", pre_tool_decision_json("deny", reason));
    let _ = stdout.flush();
}

pub(crate) struct HookRefusal {
    pub(crate) command: String,
    pub(crate) argv: Vec<String>,
    pub(crate) rule: String,
    pub(crate) disposition: backlot_model::event::RefusalDisposition,
    pub(crate) hosts: Vec<String>,
    /// Where the refused command would spawn (before any `git -C`): the
    /// provenance `role.refused` records, so a later card proposal re-applies
    /// a relative `-C` exactly once.
    pub(crate) cwd: PathBuf,
    pub(crate) reason: String,
}

pub(crate) fn classify_line_for_hook(
    line: &str,
    info: &crate::guard::StudioGuardInfo,
    env: &crate::cli::Env,
    cwd: &Path,
) -> Option<HookRefusal> {
    let ctx = crate::guard_git::GitContext::from_info(info, &info.policy, cwd, env);
    let m = crate::guard_shell::classify_command_line_with_ctx(line, &ctx);
    match m.verdict {
        crate::guard_rules::GuardVerdict::Allow => None,
        crate::guard_rules::GuardVerdict::Card { command, rule } => {
            if !m.effective_cwd.is_dir() {
                let reason = format!(
                    "refused by backlot ({rule}): working directory '{}' does not exist, so no outward card was queued; re-run with an existing repository path",
                    m.effective_cwd.display()
                );
                return Some(HookRefusal {
                    command,
                    argv: m.argv,
                    rule,
                    disposition: backlot_model::event::RefusalDisposition::Refused,
                    hosts: Vec::new(),
                    cwd: m.spawn_cwd,
                    reason,
                });
            }
            Some(HookRefusal {
                command,
                argv: m.argv,
                rule: rule.clone(),
                disposition: backlot_model::event::RefusalDisposition::Card,
                hosts: Vec::new(),
                cwd: m.spawn_cwd,
                reason: format!(
                    "refused by backlot ({rule}): sent to the person as a card; wait for the result"
                ),
            })
        }
        crate::guard_rules::GuardVerdict::RemoteCard { hosts, command } => {
            let reason = crate::guard_remote::remote_refusal_message(
                info.remote_role_key.as_deref(),
                &hosts,
                &info.remote_declined,
            );
            Some(HookRefusal {
                command,
                argv: m.argv,
                rule: "remote connection".into(),
                disposition: backlot_model::event::RefusalDisposition::Card,
                hosts,
                cwd: m.spawn_cwd,
                reason,
            })
        }
        crate::guard_rules::GuardVerdict::Refuse { command, rule } => {
            let studio_dir = crate::guard::studio_role_from_env(env).map(|(s, _)| s);
            let reason = crate::refusal_help::format_guard_refusal(
                &command,
                &rule,
                info.snapshot_error.as_deref(),
                info.role_dir.as_deref(),
                studio_dir.as_deref(),
            );
            Some(HookRefusal {
                command,
                argv: m.argv,
                rule,
                disposition: backlot_model::event::RefusalDisposition::Refused,
                hosts: Vec::new(),
                cwd: m.spawn_cwd,
                reason,
            })
        }
    }
}

fn agy_classify_pre_tool(
    payload: &serde_json::Value,
    env: &crate::cli::Env,
    eff_cwd: &Path,
) -> Option<HookRefusal> {
    let info = crate::guard::load_studio_guard_info(env);
    if (info.readonly || info.snapshot_error.is_some())
        && let Some(tool) = payload
            .get("toolCall")
            .and_then(|tc| tc.get("name"))
            .and_then(|v| v.as_str())
        && matches!(
            tool,
            "write_to_file"
                | "replace_file_content"
                | "multi_replace_file_content"
                | "notebook_edit"
                | "edit_file"
                | "write_file"
                | "apply_patch"
                | "Edit"
                | "Write"
                | "NotebookEdit"
        )
    {
        let studio_dir = crate::guard::studio_role_from_env(env).map(|(s, _)| s);
        let reason = crate::refusal_help::format_readonly_tool_refusal(
            tool,
            info.snapshot_error.as_deref(),
            info.role_dir.as_deref(),
            studio_dir.as_deref(),
        );
        return Some(HookRefusal {
            command: tool.to_string(),
            argv: vec![tool.to_string()],
            rule: "readonly file write".into(),
            disposition: backlot_model::event::RefusalDisposition::Refused,
            hosts: Vec::new(),
            cwd: eff_cwd.to_path_buf(),
            reason,
        });
    }
    let line = agy_run_command_line(payload)?;
    classify_line_for_hook(line, &info, env, eff_cwd)
}

pub(crate) fn cline_deny_json(reason: &str) -> String {
    serde_json::to_string(&serde_json::json!({
        "cancel": true,
        "errorMessage": reason,
    }))
    .unwrap_or_else(|_| r#"{"cancel":true,"errorMessage":"refused by backlot"}"#.into())
}

fn handle_cline_pre_tool(
    payload: &serde_json::Value,
    env: &crate::cli::Env,
    hook_cwd: &HookCwd,
    stdout: &mut impl Write,
) -> ExitCode {
    let Some(tc) = payload.get("tool_call") else {
        return ExitCode::SUCCESS;
    };
    if tc.get("name").and_then(|v| v.as_str()) != Some("run_commands") {
        return ExitCode::SUCCESS;
    }
    if !in_role_env(env) {
        let _ = writeln!(stdout, r#"{{"cancel":false}}"#);
        let _ = stdout.flush();
        return ExitCode::SUCCESS;
    }
    let Some(eff_cwd) = hook_cwd.as_proven() else {
        let _ = writeln!(stdout, "{}", cline_deny_json(CWD_UNPROVEN_REASON));
        let _ = stdout.flush();
        return ExitCode::SUCCESS;
    };
    let info = crate::guard::load_studio_guard_info(env);
    let cmds = tc
        .get("input")
        .and_then(|i| i.get("commands"))
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str());
    for cmd in cmds {
        if let Some(r) = classify_line_for_hook(cmd, &info, env, eff_cwd) {
            let stop_rule = crate::guard::record_verdict_with_hosts_counted(
                env,
                &r.cwd,
                &r.command,
                &r.argv,
                Some(&r.rule),
                r.disposition,
                &r.hosts,
            )
            .ok()
            .flatten();
            let reason = crate::refusal_help::append_loop_stop(r.reason, stop_rule.as_deref());
            let _ = writeln!(stdout, "{}", cline_deny_json(&reason));
            let _ = stdout.flush();
            return ExitCode::SUCCESS;
        }
    }
    let _ = writeln!(stdout, r#"{{"cancel":false}}"#);
    let _ = stdout.flush();
    ExitCode::SUCCESS
}

fn line_with_cap(payload: &serde_json::Value, ts_ms: u64, is_status: bool) -> String {
    // The trimmed strings shrink until the line fits its cap.
    [STRING_CAP, 512, 64]
        .into_iter()
        .map(|cap| line_for(payload, ts_ms, cap, is_status))
        .find(|line| line.len() <= LINE_CAP)
        .unwrap_or_else(|| "{\"ts_ms\":0}\n".into())
}

fn write_agy_allow(stdout: &mut impl Write) {
    let _ = writeln!(stdout, r#"{{"decision":"allow"}}"#);
    let _ = stdout.flush();
}

fn write_agy_deny(stdout: &mut impl Write, reason: &str) {
    let _ = writeln!(stdout, "{}", agy_deny_json(reason));
    let _ = stdout.flush();
}

/// The command the settings file runs. Always `ExitCode::SUCCESS`,
/// silent on non-PreToolUse events (stdout carries `{"decision":...}`
/// only for `agy` `PreToolUse`).
pub fn run(args: &[String]) -> ExitCode {
    let env = crate::cli::Env::process();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut stdout = std::io::stdout().lock();
    run_io_env(
        args,
        &env,
        &cwd,
        AGY_BUDGET,
        &mut std::io::stdin().lock(),
        &mut stdout,
    )
}

#[cfg(test)]
pub(crate) fn run_io(args: &[String], stdin: &mut impl Read) -> ExitCode {
    let env = crate::cli::Env::default();
    let mut sink = std::io::sink();
    run_io_env(args, &env, Path::new("."), AGY_BUDGET, stdin, &mut sink)
}

pub(crate) fn run_io_env(
    args: &[String],
    env: &crate::cli::Env,
    cwd: &Path,
    budget: std::time::Duration,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> ExitCode {
    run_io_inner(args, env, cwd, budget, stdin, stdout, None, None)
}

#[cfg(test)]
pub(crate) fn run_io_with_delay(
    args: &[String],
    env: &crate::cli::Env,
    cwd: &Path,
    budget: std::time::Duration,
    delay: Option<std::time::Duration>,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> (ExitCode, std::sync::mpsc::Receiver<()>) {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let code = run_io_inner(args, env, cwd, budget, stdin, stdout, delay, Some(done_tx));
    (code, done_rx)
}

#[cfg(test)]
struct DoneGuard(std::sync::mpsc::Sender<()>);

#[cfg(test)]
impl Drop for DoneGuard {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

pub(crate) fn in_role_env(env: &crate::cli::Env) -> bool {
    let has_role = env.get("BACKLOT_ROLE").is_some_and(|s| !s.is_empty());
    if !has_role {
        return false;
    }
    if crate::guard_machine::is_machine_role(env) {
        return true;
    }
    env.get("BACKLOT_STATE_DIR").is_some_and(|s| !s.is_empty())
        && crate::guard::role_dir_from_env(env).is_some()
}

#[allow(clippy::too_many_arguments)]
fn run_io_inner(
    args: &[String],
    env: &crate::cli::Env,
    cwd: &Path,
    budget: std::time::Duration,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
    test_delay: Option<std::time::Duration>,
    test_done: Option<std::sync::mpsc::Sender<()>>,
) -> ExitCode {
    #[cfg(test)]
    let _done_guard = test_done.map(DoneGuard);
    #[cfg(not(test))]
    let _ = test_done;
    let runner = runner_arg(args);
    if runner == Some("pi") {
        return crate::hook_pi::handle_pi_pre_tool(args, env, cwd, stdin, stdout);
    }
    let is_agy = runner == Some("agy");
    let is_cline = runner == Some("cline");
    let is_pre_event = event_arg(args) == Some("PreToolUse");
    let fail_closed_pre_tool = is_pre_event && matches!(runner, Some("claude" | "cmd"));
    let file = if is_agy {
        env.get("BACKLOT_SIGNALS_FILE")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| file_arg(args))
    } else {
        file_arg(args)
    };
    if !is_agy
        && !is_cline
        && !fail_closed_pre_tool
        && file.is_none()
        && env.get("BACKLOT_ROLE") != Some("producer")
    {
        return ExitCode::SUCCESS;
    }
    let mut buf = Vec::new();
    if stdin.take(STDIN_CAP + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 > STDIN_CAP {
        if is_agy {
            write_agy_deny(stdout, AGY_UNDECIDABLE_REASON);
        } else if fail_closed_pre_tool {
            write_pre_tool_deny(stdout, PRE_TOOL_UNDECIDABLE_REASON);
        }
        return ExitCode::SUCCESS;
    }
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&buf) else {
        if is_agy {
            write_agy_deny(stdout, AGY_UNDECIDABLE_REASON);
        } else if fail_closed_pre_tool {
            write_pre_tool_deny(stdout, PRE_TOOL_UNDECIDABLE_REASON);
        }
        return ExitCode::SUCCESS;
    };
    let hook_cwd = effective_hook_cwd(&payload, cwd);
    if is_cline {
        return handle_cline_pre_tool(&payload, env, &hook_cwd, stdout);
    }
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let normalized = normalize_payload(runner, &payload);
    let is_status = payload_invokes_backlot_status(runner, &payload, &normalized);
    let line = file
        .as_ref()
        .map(|_| line_with_cap(&normalized, ts_ms, is_status));
    let capture = crate::design_capture::prepare_hook_capture(env, &normalized, ts_ms);
    let runner_name = runner.unwrap_or("claude");
    let allow = if in_role_env(env) {
        crate::readonly_hook::decision_at(runner_name, &payload, &hook_cwd, env, ts_ms)
    } else {
        None
    };

    if !is_agy {
        let is_pre = is_pre_event || field(&payload, "hook_event_name") == Some("PreToolUse");
        if is_pre
            && matches!(runner, Some("cmd" | "claude"))
            && in_role_env(env)
            && let Some(cmd_line) = payload
                .get("tool_input")
                .and_then(|i| i.get("command"))
                .and_then(|v| v.as_str())
        {
            let Some(eff_cwd) = hook_cwd.as_proven() else {
                if let (Some(f), Some(l)) = (file, line) {
                    append(&f, &l);
                }
                if let Some((f, l)) = capture {
                    append(&f, &l);
                }
                let _ = writeln!(
                    stdout,
                    "{}",
                    pre_tool_decision_json("deny", CWD_UNPROVEN_REASON)
                );
                let _ = stdout.flush();
                return ExitCode::SUCCESS;
            };
            let info = crate::guard::load_studio_guard_info(env);
            if let Some(r) = classify_line_for_hook(cmd_line, &info, env, eff_cwd) {
                if let (Some(f), Some(l)) = (file, line) {
                    append(&f, &l);
                }
                if let Some((f, l)) = capture {
                    append(&f, &l);
                }
                let stop_rule = crate::guard::record_verdict_with_hosts_counted(
                    env,
                    &r.cwd,
                    &r.command,
                    &r.argv,
                    Some(&r.rule),
                    r.disposition,
                    &r.hosts,
                )
                .ok()
                .flatten();
                let reason = crate::refusal_help::append_loop_stop(r.reason, stop_rule.as_deref());
                let _ = writeln!(stdout, "{}", pre_tool_decision_json("deny", &reason));
                let _ = stdout.flush();
                return ExitCode::SUCCESS;
            }
            if let Some(reason) =
                crate::readonly_hook::pinned_cargo_refusal(runner_name, &payload, &hook_cwd, env)
            {
                if let (Some(f), Some(l)) = (file, line) {
                    append(&f, &l);
                }
                if let Some((f, l)) = capture {
                    append(&f, &l);
                }
                let _ = writeln!(stdout, "{}", pre_tool_decision_json("deny", reason));
                let _ = stdout.flush();
                return ExitCode::SUCCESS;
            }
            if !info.readonly
                && !info.is_audit
                && info.role_verified
                && info.runner.is_some()
                && crate::guard_shell::line_is_remote_only(cmd_line)
            {
                if let (Some(f), Some(l)) = (file, line) {
                    append(&f, &l);
                }
                if let Some((f, l)) = capture {
                    append(&f, &l);
                }
                let _ = writeln!(
                    stdout,
                    "{}",
                    pre_tool_decision_json("allow", "remote connection granted")
                );
                let _ = stdout.flush();
                return ExitCode::SUCCESS;
            }
        }
        if let (Some(f), Some(l)) = (file, line) {
            append(&f, &l);
            if let Some((_, auto)) = &allow {
                append(&f, auto);
            }
        }
        if let Some((f, l)) = capture {
            append(&f, &l);
        }
        if let Some((json, _)) = allow {
            let _ = writeln!(stdout, "{json}");
            let _ = stdout.flush();
        }
        return ExitCode::SUCCESS;
    }

    let is_pre_tool = field(&normalized, "hook_event_name") == Some("PreToolUse");
    let refused = if is_pre_tool && in_role_env(env) {
        let Some(eff_cwd) = hook_cwd.as_proven() else {
            write_agy_deny(stdout, CWD_UNPROVEN_REASON);
            return ExitCode::SUCCESS;
        };
        agy_classify_pre_tool(&payload, env, eff_cwd)
    } else {
        None
    };
    let auto = if is_pre_tool && refused.is_none() {
        allow.map(|(_, line)| line)
    } else {
        None
    };

    let worker_env = crate::cli::Env {
        vars: env.vars.clone(),
    };
    let worker_refused = refused.as_ref().map(|r| {
        (
            r.command.clone(),
            r.argv.clone(),
            r.rule.clone(),
            r.disposition,
            r.hosts.clone(),
            r.cwd.clone(),
        )
    });
    let refused_reason = refused.map(|r| r.reason);
    let auto_for_worker = auto.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        #[cfg(test)]
        let _worker_done = _done_guard;
        if let Some(d) = test_delay {
            std::thread::sleep(d);
        }
        if let (Some(f), Some(l)) = (file, line) {
            append(&f, &l);
            if let Some(auto) = auto_for_worker {
                append(&f, &auto);
            }
        }
        if let Some((f, l)) = capture {
            append(&f, &l);
        }
        let outcome = match worker_refused {
            Some((ref cmd, ref argv, ref rule, disp, ref hosts, ref eff_cwd)) => {
                crate::guard::record_verdict_with_hosts_counted(
                    &worker_env,
                    eff_cwd,
                    cmd,
                    argv,
                    Some(rule),
                    disp,
                    hosts,
                )
            }
            None => Ok(None),
        };
        let _ = tx.send(outcome);
    });

    if !is_pre_tool {
        let _ = rx.recv_timeout(budget);
        return ExitCode::SUCCESS;
    }

    let recorded = rx.recv_timeout(budget);
    match refused_reason {
        Some(reason) => {
            // The refusal is final. Recording is best effort: a timeout or
            // an error only skips the loop-stop trailer and is logged; it
            // can never turn the verdict into an allow. Machine roles take
            // this same deny path, so their fail-closed behavior is kept.
            let full = match recorded {
                Ok(Ok(stop_rule)) => {
                    crate::refusal_help::append_loop_stop(reason, stop_rule.as_deref())
                }
                Ok(Err(err)) => {
                    crate::stagelog::stage_log!("agy refusal not recorded: {err}");
                    reason
                }
                Err(_) => {
                    crate::stagelog::stage_log!("agy refusal recording timed out");
                    reason
                }
            };
            write_agy_deny(stdout, &full);
        }
        None => {
            if let Ok(Err(err)) = recorded {
                crate::stagelog::stage_log!("agy hook line not recorded: {err}");
            }
            write_agy_allow(stdout);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod batch5_tests {
    use std::io::Read;
    use std::path::Path;
    use std::process::ExitCode;
    use std::time::Duration;

    use super::{STDIN_CAP, run_io_env};
    use crate::cli::Env;
    use crate::test_support::TestDir;

    struct FailingStdin;
    impl Read for FailingStdin {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("read failed"))
        }
    }

    #[test]
    fn h14_claude_and_cmd_pre_tool_event_fails_closed_on_read_err_oversize_and_bad_json() {
        let dir = TestDir::new("backlot-hook-h14");
        let sig = dir.join("signals.jsonl");
        let sig_s = sig.to_string_lossy().into_owned();
        let env = Env::default();

        for runner in ["claude", "cmd"] {
            let args: Vec<String> = vec![
                "--runner".into(),
                runner.into(),
                "--file".into(),
                sig_s.clone(),
                "--event".into(),
                "PreToolUse".into(),
            ];

            // 1. Stdin read error -> explicit deny JSON.
            let mut out = Vec::new();
            let code = run_io_env(
                &args,
                &env,
                dir.path(),
                Duration::from_millis(500),
                &mut FailingStdin,
                &mut out,
            );
            assert_eq!(code, ExitCode::SUCCESS);
            let parsed: serde_json::Value =
                serde_json::from_slice(&out).unwrap_or_else(|e| panic!("{runner} err: {e}"));
            assert_eq!(
                parsed["hookSpecificOutput"]["permissionDecision"], "deny",
                "{runner} read error: {parsed}"
            );

            // 2. Malformed JSON -> explicit deny JSON.
            let mut bad: &[u8] = b"{not valid json";
            let mut out = Vec::new();
            let code = run_io_env(
                &args,
                &env,
                dir.path(),
                Duration::from_millis(500),
                &mut bad,
                &mut out,
            );
            assert_eq!(code, ExitCode::SUCCESS);
            let parsed: serde_json::Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(
                parsed["hookSpecificOutput"]["permissionDecision"], "deny",
                "{runner} malformed json: {parsed}"
            );

            // 3. Oversized (> STDIN_CAP) payload -> explicit deny JSON even if
            //    the first STDIN_CAP bytes happened to be valid JSON + trailing padding.
            let pad = " ".repeat(STDIN_CAP as usize + 16);
            let oversized = format!(
                "{{\"hook_event_name\":\"PreToolUse\",\"tool_input\":{{\"command\":\"git push --force\",\"description\":\"{pad}\"}}}}"
            );
            let mut rdr = oversized.as_bytes();
            let mut out = Vec::new();
            let code = run_io_env(
                &args,
                &env,
                dir.path(),
                Duration::from_millis(500),
                &mut rdr,
                &mut out,
            );
            assert_eq!(code, ExitCode::SUCCESS);
            let parsed: serde_json::Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(
                parsed["hookSpecificOutput"]["permissionDecision"], "deny",
                "{runner} oversized payload: {parsed}"
            );
        }

        // Non-PreToolUse invocation without `--event PreToolUse` remains silent on bad JSON.
        let non_pre_args: Vec<String> = vec![
            "--runner".into(),
            "claude".into(),
            "--file".into(),
            sig_s,
        ];
        let mut bad: &[u8] = b"{not valid";
        let mut out = Vec::new();
        let code = run_io_env(
            &non_pre_args,
            &env,
            Path::new("/tmp"),
            Duration::from_millis(500),
            &mut bad,
            &mut out,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(out.is_empty(), "non-PreToolUse bad json must stay silent");
    }
}
