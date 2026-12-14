//! Hook signals (S9f): the per-session settings file points every
//! Claude Code hook at `backlot hook --file <role's signals.jsonl>`,
//! which appends one JSON line per event. The stage reads the
//! file's tail — the last 16 KB — and the last line from the
//! role's own session is the role's first work source, ahead of
//! the screen sample: `PermissionRequest`, or a `permission_prompt`
//! notification, is `Blocked`; `UserPromptSubmit`, `PreToolUse`,
//! `PostToolUse` and `PostToolUseFailure` are `Working`; `Stop`,
//! `StopFailure` and an `idle_prompt` notification are `Waiting`.
//! A session that sent nothing yet has no signal state — the
//! screen answers alone.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use backlot_model::state::StudioState;
use backlot_model::summary::Work;
use serde::{Deserialize, Serialize};

/// The signals file's read window: the stage looks at the last
/// 16 KB only, so a busy session's file stays cheap.
pub const TAIL_BYTES: u64 = 16 * 1024;

/// `<studio>/roles/<role>/signals.jsonl` — the hook command's
/// `--file`.
pub fn signals_path(dir: &Path, role: &str) -> PathBuf {
    dir.join("roles").join(role).join("signals.jsonl")
}

#[derive(Debug, Clone)]
struct TailCacheEntry {
    len: u64,
    mtime_ns: i64,
    ctime_ns: i64,
    text: String,
}

fn tail_cache() -> &'static Mutex<BTreeMap<PathBuf, TailCacheEntry>> {
    static CACHE: OnceLock<Mutex<BTreeMap<PathBuf, TailCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Test/measurement counters for the local tail cache.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TailReadStats {
    pub reads: u64,
    pub hits: u64,
    pub bytes_read: u64,
}

// Per thread, not per process: the cache switch and the counters exist
// for tests and the perf harness, and libtest runs tests on parallel
// threads that all call `tail` — global counters made the cache tests
// count each other's reads.
thread_local! {
    static TAIL_CACHE_ENABLED: Cell<bool> = const { Cell::new(true) };
    static TAIL_STATS: Cell<TailReadStats> = const {
        Cell::new(TailReadStats { reads: 0, hits: 0, bytes_read: 0 })
    };
}

fn tail_stats(f: impl FnOnce(&mut TailReadStats)) {
    TAIL_STATS.with(|cell| {
        let mut stats = cell.get();
        f(&mut stats);
        cell.set(stats);
    });
}

#[cfg(test)]
pub fn tail_cache_set_enabled(enabled: bool) {
    TAIL_CACHE_ENABLED.with(|c| c.set(enabled));
}

pub fn tail_perf_reset() {
    TAIL_STATS.with(|c| c.set(TailReadStats::default()));
}

pub fn tail_perf_snapshot() -> TailReadStats {
    TAIL_STATS.with(Cell::get)
}

/// The last line a session sent — the fields the stage uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    #[serde(default)]
    pub ts_ms: u64,
    #[serde(default)]
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_input: Option<serde_json::Value>,
    /// agy's model-call number within one message (`invocationNum`,
    /// written by [`crate::hook`]): `0` is the call that reads the
    /// message, later ones continue the same turn. Absent for other
    /// runners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation: Option<u64>,
}

impl Signal {
    /// The work state the event reports — `None` for an event with
    /// no mapping; the screen answers then.
    pub fn work(&self) -> Option<Work> {
        match self.event.as_str() {
            "PermissionRequest" => Some(Work::Blocked),
            "UserPromptSubmit" | "ModelStep" | "PreToolUse" | "PostToolUse"
            | "PostToolUseFailure" => Some(Work::Working),
            "PostInvocation" | "Stop" | "StopFailure" => Some(Work::Waiting),
            "Notification" => match self.notification_type.as_deref() {
                Some("permission_prompt") => Some(Work::Blocked),
                Some("idle_prompt") => Some(Work::Waiting),
                _ => None,
            },
            _ => None,
        }
    }

    /// The command or path a `PermissionRequest` names — Bash's
    /// `command`, else a file tool's `file_path`.
    pub fn tool_target(&self) -> Option<&str> {
        let input = self.tool_input.as_ref()?;
        input
            .get("command")
            .and_then(|v| v.as_str())
            .or_else(|| input.get("file_path").and_then(|v| v.as_str()))
    }
}

/// The file's last [`TAIL_BYTES`] as text, the partial first line
/// dropped. A missing or unreadable file reads as empty.
pub fn tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    tail_stats(|s| s.reads += 1);
    let Ok(meta) = std::fs::metadata(path) else {
        return String::new();
    };
    let len = meta.len();
    let mtime_ns = meta.mtime().max(0) * 1_000_000_000 + meta.mtime_nsec().max(0);
    let ctime_ns = meta.ctime().max(0) * 1_000_000_000 + meta.ctime_nsec().max(0);
    if TAIL_CACHE_ENABLED.with(Cell::get)
        && let Ok(cache) = tail_cache().lock()
        && let Some(cached) = cache.get(path)
        && cached.len == len
        && cached.mtime_ns == mtime_ns
        && cached.ctime_ns == ctime_ns
    {
        tail_stats(|s| s.hits += 1);
        return cached.text.clone();
    }

    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let start = len.saturating_sub(TAIL_BYTES);
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(start)).is_err() || f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    tail_stats(|s| s.bytes_read += buf.len() as u64);
    let text = String::from_utf8_lossy(&buf);
    let text = if start == 0 {
        text.into_owned()
    } else {
        match text.find('\n') {
            Some(i) => text[i + 1..].to_string(),
            None => String::new(),
        }
    };
    if TAIL_CACHE_ENABLED.with(Cell::get)
        && let Ok(mut cache) = tail_cache().lock()
    {
        cache.insert(
            path.to_path_buf(),
            TailCacheEntry {
                len,
                mtime_ns,
                ctime_ns,
                text: text.clone(),
            },
        );
    }
    text
}

/// A machine signals read's verdict (B4 slice 4).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RemoteTail {
    /// The file read; its last [`TAIL_BYTES`] as text (empty for a missing
    /// file — `tail` prints nothing then and exits 0).
    Text(String),
    /// The call timed out, was truncated, or failed: the stage keeps the
    /// last known tail and raises no false `working`.
    KeepLast,
}

/// The machine role's `signals.jsonl` tail, through `machine.exec
/// ["tail", "-c", "16384", <file>]` (B4 slice 4).
///
/// The hub's tail is a **byte** window ([`TAIL_BYTES`]); `file.read` is
/// line-windowed and cannot express it. `tail -c` keeps the window
/// exactly — the same last 16 KB the hub reads — and drops the partial
/// first line a mid-line cut leaves, so a machine session's last line is
/// classified exactly as a hub session's. A missing file is empty (not an
/// error); a timeout or truncation keeps the last known tail.
///
/// This blocks on the worker bridge, so the caller runs it off the
/// current-thread runtime.
pub(crate) fn tail_remote(
    exec: &crate::remote_git::ExecBridge,
    machine: &str,
    path: &str,
) -> RemoteTail {
    let params = hc_proto::exec::ExecParams {
        on: Some(machine.to_string()),
        argv: vec![
            "tail".into(),
            "-c".into(),
            TAIL_BYTES.to_string(),
            path.to_string(),
        ],
        timeout: Some(crate::remote_git::git_timeout_secs()),
        ..Default::default()
    };
    let out = match exec(params) {
        Ok(out) => out,
        // A transport timeout or a closed wire: keep the last tail.
        Err(_) => return RemoteTail::KeepLast,
    };
    if out.timed_out || out.truncated {
        return RemoteTail::KeepLast;
    }
    let Some(text) = out.stdout_text() else {
        return RemoteTail::KeepLast;
    };
    if out.code.unwrap_or(-1) != 0 {
        // `tail` on a missing file (or an unreadable one) — empty, and no
        // failure: a session that wrote nothing has no signal.
        return RemoteTail::Text(String::new());
    }
    // `tail -c` gives the whole file when it fits; a window that exactly
    // fills `TAIL_BYTES` may start mid-line, so drop its partial first
    // line — exactly the hub's rule for a cut window.
    if text.len() as u64 >= TAIL_BYTES {
        return RemoteTail::Text(match text.find('\n') {
            Some(i) => text[i + 1..].to_string(),
            None => String::new(),
        });
    }
    RemoteTail::Text(text)
}

/// One line as a [`Signal`], when it parses and names `session_id`
/// — `None` for another session's line or an unparseable one.
fn parse(line: &str, session_id: &str) -> Option<Signal> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    (v.get("session_id").and_then(|s| s.as_str()) == Some(session_id)).then(|| Signal {
        ts_ms: v.get("ts_ms").and_then(|t| t.as_u64()).unwrap_or(0),
        event: v
            .get("event")
            .and_then(|e| e.as_str())
            .unwrap_or_default()
            .into(),
        notification_type: v
            .get("notification_type")
            .and_then(|n| n.as_str())
            .map(String::from),
        error: v.get("error").and_then(|e| e.as_str()).map(String::from),
        cwd: v.get("cwd").and_then(|c| c.as_str()).map(String::from),
        tool_name: v
            .get("tool_name")
            .and_then(|n| n.as_str())
            .map(String::from),
        tool_input: v.get("tool_input").cloned(),
        invocation: v.get("invocation").and_then(|n| n.as_u64()),
    })
}

/// The last line `session_id` sent in `tail` that maps to a work
/// state — `None` when the session sent none. An event that maps
/// to nothing, such as an `auth_success` notification, is skipped:
/// it is not a reason to hand the role back to the screen.
pub fn last_work(tail: &str, session_id: &str) -> Option<Signal> {
    tail.lines()
        .rev()
        .filter_map(|line| parse(line, session_id))
        .find(|s| s.work().is_some())
}

/// Whether `tail` contains at least one parseable signal for
/// `session_id`.
pub fn has_session_signal(tail: &str, session_id: &str) -> bool {
    tail.lines().any(|line| parse(line, session_id).is_some())
}

/// The newest non-empty `session_id` written at or after `since_ms`.
/// An ultra-short `PostLaunch` role can close before the watch recorded
/// its `RoleSession`; the flush then reads the session from the role's
/// own signals instead. The `since_ms` guard keeps a prior consult's
/// session (`v8-3`) from bleeding into a freshly started one.
pub(crate) fn newest_session_id(tail: &str, since_ms: u64) -> Option<String> {
    tail.lines().rev().find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        if v.get("ts_ms")
            .and_then(|t| t.as_u64())
            .is_none_or(|t| t < since_ms)
        {
            return None;
        }
        v.get("session_id")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
    })
}

/// The newest `UserPromptSubmit` hook signal (including `agy`'s
/// `PreInvocation`, which [`crate::hook`] normalizes onto this name)
/// for `session_id` in `tail`, if any. agy fires `PreInvocation` before
/// every model call of a turn; only invocation `0` reads a new message,
/// so a later one is the same turn going on, not a prompt.
pub fn last_prompt_submit(tail: &str, session_id: &str) -> Option<Signal> {
    tail.lines()
        .rev()
        .filter_map(|line| parse(line, session_id))
        .find(Signal::is_prompt_submit)
}

/// `true` for a line that is (or was) a permission prompt: the
/// `PermissionRequest` itself or its `permission_prompt` chime.
impl Signal {
    pub(crate) fn asks(&self) -> bool {
        self.event == "PermissionRequest"
            || (self.event == "Notification"
                && self.notification_type.as_deref() == Some("permission_prompt"))
    }

    fn is_prompt_submit(&self) -> bool {
        matches!(self.event.as_str(), "UserPromptSubmit" | "PreInvocation")
            && self.invocation.is_none_or(|n| n == 0)
    }

    fn is_mid_turn_step(&self) -> bool {
        (self.event == "UserPromptSubmit" && self.invocation.is_some_and(|n| n > 0))
            || self.event == "ModelStep"
    }

    fn is_post_invocation(&self) -> bool {
        self.event == "PostInvocation" || (self.event == "Stop" && self.invocation.is_some())
    }
}

/// The tail's first non-`Notification` line back from the end.
fn first_event(tail: &str, session_id: &str) -> Option<Signal> {
    tail.lines()
        .rev()
        .filter_map(|line| parse(line, session_id))
        .find(|s| s.event != "Notification")
}

/// The newest non-`Notification` signal. Turn-end capture uses this so a
/// trailing `idle_prompt` chime cannot shadow the `Stop` it follows.
pub(crate) fn last_non_notification(tail: &str, session_id: &str) -> Option<Signal> {
    first_event(tail, session_id)
}

/// Settle window for an `agy` `PostInvocation` hook before treating
/// `Waiting` as a real turn end rather than a mid-turn step boundary.
pub(crate) const POST_INVOCATION_SETTLE_MS: u64 = 500;

/// True when `work` is `Waiting` on a settled turn boundary (not an
/// unsettled `PostInvocation` pause mid-turn).
pub(crate) fn waiting_settled(
    tail: Option<&str>,
    session_id: Option<&str>,
    work: Work,
    now_ms: Option<u64>,
) -> bool {
    if work != Work::Waiting {
        return false;
    }
    let Some(sig) = session_id
        .zip(tail)
        .and_then(|(sid, t)| last_non_notification(t, sid))
    else {
        return true;
    };
    if sig.is_post_invocation() {
        return now_ms.is_some_and(|now| now.saturating_sub(sig.ts_ms) > POST_INVOCATION_SETTLE_MS);
    }
    true
}

/// True when a turn-start `UserPromptSubmit` (`invocation` `0` or absent) /
/// `PreInvocation` signal at `prompt_ts` follows a settled turn boundary
/// (e.g. `Stop` without `invocation`, `StopFailure`, or a stale `>500 ms`
/// `PostInvocation` / `Stop` with `invocation`) rather than an `agy` mid-turn step.
pub(crate) fn prompt_after_settled_turn(
    tail: Option<&str>,
    session_id: Option<&str>,
    runner: &str,
    prompt_ts: u64,
) -> bool {
    let Some((sid, tail)) = session_id.zip(tail) else {
        return true;
    };
    let mut matched = false;
    let mut prev: Option<Signal> = None;
    for sig in tail.lines().rev().filter_map(|line| parse(line, sid)) {
        if !matched {
            if sig.ts_ms == prompt_ts && sig.is_prompt_submit() {
                matched = true;
            }
            continue;
        }
        if sig.event == "Notification" {
            continue;
        }
        prev = Some(sig);
        break;
    }
    let Some(prev) = prev else {
        return true;
    };
    if prev.is_post_invocation() {
        return prompt_ts.saturating_sub(prev.ts_ms) > POST_INVOCATION_SETTLE_MS;
    }
    if runner == "agy"
        && (prev.is_mid_turn_step()
            || matches!(
                prev.event.as_str(),
                "PreToolUse" | "PostToolUse" | "PostToolUseFailure"
            ))
    {
        return false;
    }
    true
}

/// The request the role is still waiting on: the first
/// non-`Notification` line back from the end, when it is an
/// unanswered `PermissionRequest`. A `permission_prompt`
/// notification is the same prompt's six-second chime, not a
/// change of prompt — any other event ends the request, and a
/// request whose `ts_ms` is in `answered` already got its key.
pub fn pending_request(
    tail: &str,
    session_id: &str,
    answered: &std::collections::BTreeSet<u64>,
) -> Option<Signal> {
    let s = first_event(tail, session_id)?;
    (s.event == "PermissionRequest" && !answered.contains(&s.ts_ms)).then_some(s)
}

/// The session's work state from its signals: the last mapped
/// line, except that a prompt line reads `Blocked` only while its
/// request is pending — Claude Code emits no hook between the
/// answer and the tool's own `PostToolUse`, so an answered
/// request reads `Working` until the next signal. A chime with no
/// request behind it — a sandbox prompt sends none — keeps its
/// own `Blocked`.
pub fn state(
    tail: &str,
    session_id: &str,
    answered: &std::collections::BTreeSet<u64>,
) -> Option<Work> {
    let s = last_work(tail, session_id)?;
    if !s.asks() {
        return s.work();
    }
    match first_event(tail, session_id) {
        Some(f) if f.event == "PermissionRequest" => Some(if answered.contains(&f.ts_ms) {
            Work::Working
        } else {
            Work::Blocked
        }),
        _ => s.work(),
    }
}

/// The `PermissionRequest`s the stage already answered for `role`:
/// every closed `permission prompt` attention that cleared
/// `sent <key>` and was bound to a request — its
/// `attention/<seq>.signal` names the request. Rebuilt from the
/// ledger each sample, so a stage restart does not raise the same
/// request again nor send its key twice.
pub fn answered_requests(
    dir: &Path,
    state: &StudioState,
    role: &str,
) -> std::collections::BTreeSet<u64> {
    state
        .attention
        .iter()
        .filter(|a| {
            a.role == role
                && !a.open
                && a.cleared_reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with("sent "))
        })
        .filter_map(|a| {
            std::fs::read_to_string(dir.join("attention").join(format!("{}.signal", a.seq))).ok()
        })
        .filter_map(|s| serde_json::from_str::<Signal>(&s).ok())
        .map(|s| s.ts_ms)
        .collect()
}

/// How long a fresh `Working` hook signal (such as `UserPromptSubmit`)
/// outranks a trustworthy `Waiting` core status + `Waiting` screen while
/// the screen and core catch up.
pub const SIGNAL_STALE_MS: u64 = 5_000;

/// Per-`(studio, role)` state tracking screen interrupt markers across
/// samples so an older interrupted turn still sitting in scrollback does
/// not cancel a later turn's fresh `Working` signal.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct InterruptTrack {
    pub prev_count: usize,
    pub ended_sig_ts_ms: Option<u64>,
}

/// Track whether `runner`'s screen shows an interrupt marker ending the
/// current turn. Returns `true` when an active interrupt ends the turn.
pub(crate) fn note_interrupt(
    slot: &mut Option<InterruptTrack>,
    runner: &str,
    screen: &str,
    signal: Option<&Signal>,
    signal_work: Option<Work>,
) -> bool {
    let count = crate::runners::work::interrupt_count(runner, screen);
    let screen_interrupted = crate::runners::work::interrupted(runner, screen);
    if signal_work != Some(Work::Working) {
        *slot = Some(InterruptTrack {
            prev_count: count,
            ended_sig_ts_ms: None,
        });
        return screen_interrupted;
    }
    let sig_ts = signal.map_or(0, |s| s.ts_ms);
    let ended = match *slot {
        None => screen_interrupted.then_some(sig_ts),
        Some(prev) => (screen_interrupted
            && (count > prev.prev_count || prev.ended_sig_ts_ms == Some(sig_ts)))
        .then_some(sig_ts),
    };
    *slot = Some(InterruptTrack {
        prev_count: count,
        ended_sig_ts_ms: ended,
    });
    ended.is_some()
}

/// Update `track` for `pair` and return whether an active interrupt ends
/// the current turn.
pub(crate) fn note_role_interrupt(
    track: &std::cell::RefCell<BTreeMap<(String, String), InterruptTrack>>,
    pair: &(String, String),
    runner: &str,
    screen: &str,
    signal: Option<&Signal>,
    signal_work: Option<Work>,
) -> bool {
    let mut map = track.borrow_mut();
    let mut slot = map.remove(pair);
    let hit = note_interrupt(&mut slot, runner, screen, signal, signal_work);
    if let Some(updated) = slot {
        map.insert(pair.clone(), updated);
    }
    hit
}

/// Whether `runner`'s structured core status reliably reports `idle` /
/// `done` / `waiting` — native OSC 7501 (`devin`, `agy`) or fork screen
/// inference (`claude`, `codex`, `opencode`, `cursor`, `cmd`). `ScreenOnly`
/// runners (`cline`, `fake`) and unknown runners return `false`.
pub fn structured_idle_trustworthy(runner: &str) -> bool {
    backlot_model::caps::get(runner).is_some_and(|c| {
        matches!(
            c.status_source,
            backlot_model::caps::StatusSource::Native
                | backlot_model::caps::StatusSource::ForkInference
        )
    })
}

/// Whether `runner` reports its own status (native OSC 7501: `devin`,
/// `agy`), so a `working` core status after a `Stop` hook is the runner's
/// own word, not a screen inference.
pub fn structured_working_native(runner: &str) -> bool {
    backlot_model::caps::get(runner)
        .is_some_and(|c| c.status_source == backlot_model::caps::StatusSource::Native)
}

/// Whether a working hook signal stamped at `signal_ts_ms` is older than
/// [`SIGNAL_STALE_MS`] as of `now_ms`.
pub fn is_stale(signal_ts_ms: Option<u64>, now_ms: u64) -> bool {
    signal_ts_ms.is_none_or(|ts| now_ms.saturating_sub(ts) > SIGNAL_STALE_MS)
}

/// Inputs to [`combine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkInputs<'a> {
    pub runner: &'a str,
    pub signal: Option<Work>,
    pub signal_ts_ms: Option<u64>,
    pub interrupted: bool,
    pub structured: Option<Work>,
    pub screen: Work,
    pub now_ms: u64,
}

/// The work-map answer from the three sources, in order: hook signal
/// (S9f), terminal structured state (S12d), and the stage's screen
/// read. `Blocked` from any source wins. An interrupt marker on screen
/// ends the turn (`Waiting`); a native-status runner still reporting
/// `working` after its `Stop` stays `Working`; and once a `Working` signal outlives
/// [`SIGNAL_STALE_MS`] on a runner with trustworthy structured status, a
/// `Waiting` core + `Waiting` screen overrides the stale signal.
pub fn combine(inputs: &WorkInputs<'_>) -> Work {
    if [inputs.signal, inputs.structured, Some(inputs.screen)].contains(&Some(Work::Blocked)) {
        return Work::Blocked;
    }
    if inputs.interrupted && matches!(inputs.signal, None | Some(Work::Working)) {
        return Work::Waiting;
    }
    // A runner that reports its own status still says `working` after the
    // turn's `Stop`: agy keeps it while a background task it started runs
    // past the end of the invocation (its footer shows `1 task(s)`), which
    // is what hc-tui shows. The `Stop` hook only ends one invocation.
    if inputs.signal == Some(Work::Waiting)
        && inputs.structured == Some(Work::Working)
        && structured_working_native(inputs.runner)
    {
        return Work::Working;
    }
    if inputs.signal == Some(Work::Working)
        && is_stale(inputs.signal_ts_ms, inputs.now_ms)
        && structured_idle_trustworthy(inputs.runner)
        && inputs.structured == Some(Work::Waiting)
        && inputs.screen == Work::Waiting
    {
        return Work::Waiting;
    }
    inputs.signal.or(inputs.structured).unwrap_or(inputs.screen)
}

/// `role` → StopFailure error for every recorded role whose last
/// signal is a `StopFailure` — what `backlot status` and the
/// summary's `failed` show as `last turn failed: <error>`.
pub fn failed_roles(dir: &Path, state: &StudioState) -> BTreeMap<String, String> {
    state
        .roles
        .iter()
        .filter_map(|(role, r)| {
            let sid = r.session_id.as_deref()?;
            let s = last_work(&tail(&signals_path(dir, role)), sid)?;
            (s.event == "StopFailure").then(|| {
                (
                    role.clone(),
                    s.error.clone().unwrap_or_else(|| "unknown".into()),
                )
            })
        })
        .collect()
}
