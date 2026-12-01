//! B4 slice 3: the machine base, the clean clone and git over
//! `machine.exec`.
//!
//! A studio bound to a machine (`host-b`) keeps its ledger and summary on
//! the hub but its work areas, role dirs, hooks and prompts on the
//! machine, under one base (decision 1):
//! `<XDG_STATE_HOME:-$HOME/.local/state>/backlot/remote/<studio>/`. The
//! base is found once, with a single `machine.exec`, and recorded on the
//! hub as `studio.worker` so a replay never calls the machine again.
//!
//! Git for that studio runs on the machine, through
//! `machine.exec{on, argv: ["git", …]}`, behind the same [`GitRun`] seam
//! every work-area, range, prune and liveness call already drives. A
//! `timed_out` or `truncated` answer is a failure, never a partial
//! success.

use std::sync::Arc;

use hc_proto::client::{CallError, Client};
use hc_proto::exec::{ExecParams, ExecResult};

use crate::gitcmd::{GitOut, GitRun};

/// A `machine.exec` failure the caller reports. `GIT_TIMEOUT` maps to a
/// [`GitOut`]; every other failure fails the git call outright.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ExecError {
    /// The core answered a structured error (usually: unsupported, or
    /// permission/shape error).
    Rpc(String),
    /// The machine or core is unreachable (`unavailable`).
    Unavailable(String),
    /// No reply inside the call's own deadline.
    Timeout,
    /// The wire is gone; the stage is fatal on this as it is on any
    /// dead-wire call.
    Closed,
    /// The core does not offer `machine.exec`.
    Unsupported(String),
    /// The result's base64 did not decode.
    Shape(String),
    /// The program ran out of time; the core ended it and kept what it
    /// printed. A failure: the output is partial, never a result.
    TimedOut,
    /// The program wrote more than the core kept. A failure: the output
    /// is incomplete, never a result.
    Truncated,
}

impl ExecError {
    /// Whether this failure came from an unreachable machine (`unavailable`).
    pub(crate) fn is_unavailable(&self) -> bool {
        matches!(self, ExecError::Unavailable(_))
    }

    /// The one-line reason a git shim puts in `GitOut::stderr`.
    pub(crate) fn line(&self) -> String {
        match self {
            ExecError::Rpc(e) | ExecError::Unavailable(e) => e.clone(),
            ExecError::Timeout => "machine.exec timed out".into(),
            ExecError::Closed => "the core connection closed".into(),
            ExecError::Unsupported(e) => format!("machine.exec unsupported: {e}"),
            ExecError::Shape(e) => format!("machine.exec result: {e}"),
            ExecError::TimedOut => "machine.exec timed out on the machine".into(),
            ExecError::Truncated => "machine.exec output was truncated".into(),
        }
    }
}

impl From<CallError> for ExecError {
    fn from(e: CallError) -> ExecError {
        match e {
            CallError::Rpc(r) if r.is_kind(hc_proto::jsonrpc::error_kind::UNAVAILABLE) => {
                ExecError::Unavailable(r.to_string())
            }
            CallError::Rpc(r) => ExecError::Rpc(r.to_string()),
            CallError::Timeout => ExecError::Timeout,
            CallError::Closed => ExecError::Closed,
            CallError::Unsupported { method, reason } => {
                ExecError::Unsupported(format!("{method}: {reason}"))
            }
            other => ExecError::Rpc(other.to_string()),
        }
    }
}

impl ExecError {
    /// Whether the core answered `not_found` — the one `file.*` failure a
    /// missing role file reads as `None`, not an error.
    pub(crate) fn is_not_found(&self) -> bool {
        matches!(self, ExecError::Rpc(r) if r.starts_with("not_found") || r.contains("not found"))
    }
}

/// Whether an `io::Error` came from an `unavailable` remote machine call.
pub(crate) fn is_unavailable_io(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotConnected
}

/// The `io::Error` a failed `file.*` call becomes for the synchronous
/// driver seam: `NotFound` for a missing file, `NotConnected` for an
/// unreachable machine (`unavailable`), and `Other` otherwise.
pub(crate) fn file_io(e: &ExecError) -> std::io::Error {
    if e.is_not_found() {
        std::io::Error::new(std::io::ErrorKind::NotFound, e.line())
    } else if e.is_unavailable() {
        std::io::Error::new(std::io::ErrorKind::NotConnected, e.line())
    } else {
        std::io::Error::other(e.line())
    }
}

/// The answer git callers read: either a clean [`GitOut`] or the
/// failure line to report. A `timed_out` or `truncated` answer reads as a
/// nonzero `GitOut` whose stderr is the failure, never a partial success.
pub(crate) fn git_out(result: Result<ExecResult, ExecError>, argv: &[&str]) -> GitOut {
    match result {
        Ok(out) if out.timed_out => GitOut {
            code: -1,
            stdout: String::new(),
            stderr: format!("git timed out on the machine: git {}", argv.join(" ")),
        },
        Ok(out) if out.truncated => GitOut {
            code: -1,
            stdout: String::new(),
            stderr: format!(
                "git output was truncated on the machine: git {}",
                argv.join(" ")
            ),
        },
        Ok(out) => {
            let (Some(stdout), Some(stderr)) = (out.stdout_text(), out.stderr_text()) else {
                return GitOut {
                    code: -1,
                    stdout: String::new(),
                    stderr: ExecError::Shape("stdout or stderr was not valid UTF-8 base64".into())
                        .line(),
                };
            };
            GitOut {
                code: out.code.unwrap_or(-1),
                stdout,
                stderr,
            }
        }
        Err(e) => GitOut {
            code: -1,
            stdout: String::new(),
            stderr: e.line(),
        },
    }
}

/// The machine a studio runs on, and the `machine.exec` bridge the stage
/// uses to reach it. The bridge is a plain closure: a caller installs
/// [`RemoteGit`] without knowing how the stage's async runtime reaches
/// the core.
pub(crate) type ExecBridge = Arc<dyn Fn(ExecParams) -> Result<ExecResult, ExecError> + Send + Sync>;

/// One `file.*` call a [`FileBridge`] runs.
pub(crate) enum FileRequest {
    /// `file.read`.
    Read(hc_proto::file::FileReadParams),
    /// `file.write`.
    Write(hc_proto::file::FileWriteParams),
}

/// What one [`FileRequest`] produced.
pub(crate) enum FileAnswer {
    Read(hc_proto::file::FileReadResult),
    Write(#[allow(dead_code)] hc_proto::file::FileResult),
}

/// The `file.read`/`file.write` bridge, the synchronous side of the
/// stage's role-file seam (B4 slice 4). Like [`ExecBridge`] it is a plain
/// closure a caller installs; production builds it on the stage's worker
/// thread, so a role's file writes never block the tick's runtime.
pub(crate) type FileBridge =
    Arc<dyn Fn(FileRequest) -> Result<FileAnswer, ExecError> + Send + Sync>;

/// `machine.exec` through a [`Client`] — the production bridge, built by
/// the stage on its own worker thread.
pub(crate) fn client_bridge(client: Client) -> ExecBridge {
    crate::exec_bridge::bridge_for(client)
}

/// `file.read`/`file.write` through a [`Client`] — the production file
/// bridge, built by the stage on its own worker thread.
pub(crate) fn client_file_bridge(client: Client) -> FileBridge {
    crate::exec_bridge::file_bridge_for(client)
}

/// A `GitRun` that runs git on `machine` through `exec`: `git -C <cwd>
/// <argv>` where the caller's argv does not already name a `-C`.
///
/// The stage's [`GitRun`] seam is a `FnMut(&[&str], &str)`; the machine
/// path is built from those two arguments exactly as `real_git` builds
/// it: the argv as given, in `cwd`. `git` callers already pass an
/// explicit `-C`; a caller that does not is given `cwd` as the work
/// tree exactly as the local runner's `current_dir` would.
pub(crate) struct RemoteGit {
    machine: String,
    exec: ExecBridge,
    timeout: f64,
}

impl RemoteGit {
    /// A remote git runner for `machine`, driven by `exec`, bounded by
    /// `timeout` seconds (the core caps at 600).
    pub(crate) fn new(machine: impl Into<String>, exec: ExecBridge, timeout: f64) -> RemoteGit {
        RemoteGit {
            machine: machine.into(),
            exec,
            timeout,
        }
    }

    /// The runner a work-area caller drives: it owns the machine name and
    /// the bridge, so it outlives any one call.
    pub(crate) fn runner(self: &Arc<Self>) -> Box<GitRun<'static>> {
        let this = Arc::clone(self);
        Box::new(move |argv: &[&str], cwd: &str| this.run_sync(argv, cwd))
    }

    /// One `git` call in `cwd`, through `machine.exec`, with the machine
    /// name on it. `argv` is exactly what a local `real_git(argv, cwd)`
    /// would spawn; `cwd` becomes the exec's `cwd`.
    pub(crate) fn run_sync(&self, argv: &[&str], cwd: &str) -> GitOut {
        let mut full: Vec<String> = vec!["git".into()];
        full.extend(argv.iter().map(|a| a.to_string()));
        let params = ExecParams {
            on: Some(self.machine.clone()),
            argv: full,
            cwd: Some(cwd.to_string()),
            env: Default::default(),
            timeout: Some(self.timeout),
            line: None,
            input: None,
        };
        git_out((self.exec)(params), argv)
    }
}

/// The `machine.exec` timeout, in whole seconds, for a git step — the
/// same bound `real_git` uses ([`crate::gitcmd::GIT_TIMEOUT`]).
pub(crate) fn git_timeout_secs() -> f64 {
    crate::gitcmd::GIT_TIMEOUT.as_secs_f64()
}

/// The driver a studio's git and work paths use, chosen from the ledger's
/// [`StudioConfig`](backlot_model::state::StudioConfig): a hub studio gets
/// a [`crate::driver::LocalDriver`], a machine studio an
/// [`crate::driver::HcRemoteDriver`] whose git runs `machine.exec{on}`.
/// `client` is the core connection (a machine needs it); a hub studio
/// ignores it. Callers that already hold a stage's shared git pass it, so
/// a test's replacement reaches every call.
pub(crate) fn driver_for(
    cfg: Option<&backlot_model::state::StudioConfig>,
    git: crate::driver::SharedGit,
    client: Option<&Client>,
) -> Box<dyn crate::driver::MachineDriver> {
    match (cfg.and_then(|c| c.machine.clone()), client) {
        (Some(machine), Some(client)) => Box::new(crate::driver::HcRemoteDriver::with_bridges(
            machine,
            git,
            client_bridge(client.clone()),
            client_file_bridge(client.clone()),
        )),
        _ => Box::new(crate::driver::LocalDriver::with_git(git)),
    }
}

/// The base a studio's work areas live under: the machine base for a
/// machine studio (its recorded `worker_dir`), or the hub studio dir for
/// a hub studio. `None` for a machine studio whose base the stage has not
/// recorded yet — there is nothing to prune on the machine.
pub(crate) fn work_base(
    cfg: Option<&backlot_model::state::StudioConfig>,
    hub_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    match cfg {
        Some(c) if c.machine.is_some() => c.worker_dir.as_deref().map(std::path::PathBuf::from),
        _ => Some(hub_dir.to_path_buf()),
    }
}

/// One `machine.exec` of a shell line on `machine`, bounded by `timeout`
/// seconds — the base discovery uses it. The result's stdout (base64
/// decoded) and exit code come back; `timed_out` or `truncated` is a
/// failure, never a partial success.
pub(crate) fn exec_line(
    exec: &ExecBridge,
    machine: &str,
    line: &str,
    timeout: f64,
) -> Result<GitOut, ExecError> {
    let params = ExecParams {
        on: Some(machine.to_string()),
        line: Some(line.to_string()),
        timeout: Some(timeout),
        ..Default::default()
    };
    match exec(params)? {
        out if out.timed_out => Err(ExecError::TimedOut),
        out if out.truncated => Err(ExecError::Truncated),
        out => Ok(GitOut {
            code: out.code.unwrap_or(-1),
            stdout: out.stdout_text().unwrap_or_default(),
            stderr: out.stderr_text().unwrap_or_default(),
        }),
    }
}
