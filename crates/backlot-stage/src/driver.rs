//! The seam between the stage and the machine a studio's roles run on.
//!
//! Every core and OS call the stage makes for a role — its terminal,
//! git in its work area, and the files the stage writes for it or reads
//! back — goes through [`MachineDriver`]. Slice 1 has one
//! implementation, [`LocalDriver`], which makes exactly today's calls on
//! this host: the core's terminal methods, `git` through
//! [`crate::gitcmd::real_git`], and plain `std::fs`. A later slice adds
//! one that addresses a studio's machine (`host-b/t7`, `machine.exec{on}`,
//! `file.write{on}`) without touching a caller.
//!
//! The core connection is a parameter of each call, not a field: the
//! stage's `client` is reassigned when the wire heals, and a driver that
//! captured a clone would keep calling the dead one.
//!
//! What is not in the trait yet, with the reason it cannot move in slice 1:
//!
//! - the check spawn, the process-tree probe and the work-area probe:
//!   the existing tests inject them by assigning the matching
//!   [`crate::daemon::Stage`] field, so routing them through the trait
//!   would have to edit those tests — forbidden by "tests pass
//!   unchanged". The work-area probe's `git status` still runs through
//!   [`MachineDriver::git`], so its git side is routed;
//! - the signals tail: `file.read` is line-windowed where the tail is a
//!   16 KB byte window (audit §2.2.3), so a byte-windowed read has to
//!   land first;
//! - Hollywood's own terminal: the overseer is hub-only, like the daemon
//!   terminal (audit §1.1), so it stays on the core directly.

use std::cell::{RefCell, RefMut};
use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use hc_proto::client::{CallError, Client};
use hc_proto::terminal::{ReadParams, ReadResult, RunParams, RunResult, Terminal, TerminalParams};
use serde_json::{Value, json};

use crate::gitcmd::{GitRun, real_git};

/// A driver call's answer, boxed so the trait stays object-safe.
pub type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// An owned `terminal.send` future — what the stage spawns off the tick.
pub type SendFuture = Pin<Box<dyn Future<Output = Result<Value, CallError>> + Send>>;

/// A `terminal.send` sender the delivery pass can spawn: it owns its
/// core handle, so it outlives the borrow of the driver.
pub type SendHandle = Arc<dyn Fn(String, String, Duration) -> SendFuture + Send + Sync>;

/// Every call the stage makes for a studio's roles and their work.
///
/// Terminal methods take the core's terminal address as a string
/// (`t7`, or `host-b/t7` once a role lives on another machine), so a
/// remote driver fits without a caller change. `core` is the stage's
/// connection: a remote driver will use it for `on`-qualified calls and
/// address-based routes alike.
pub trait MachineDriver {
    /// `terminal.run`: start a role's program.
    fn run<'a>(&self, core: &'a Client, params: RunParams)
    -> Fut<'a, Result<RunResult, CallError>>;
    /// `terminal.get`: one terminal's facts.
    fn get<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Terminal, CallError>>;
    /// `terminal.kill`: end a terminal's program.
    fn kill<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Terminal, CallError>>;
    /// `terminal.rm`: remove a finished terminal's record.
    fn rm<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Value, CallError>>;
    /// `terminal.read`: a role's screen.
    fn read<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<ReadResult, CallError>>;
    /// `terminal.send`: type a line into a role's terminal.
    fn send<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        text: &str,
    ) -> Fut<'a, Result<Value, CallError>>;
    /// [`send`](Self::send) as an owned handle for an off-loop send with
    /// its own deadline — the delivery pass holds up to three minutes.
    fn send_handle(&self, core: &Client) -> SendHandle;
    /// `terminal.keys`: press keys on a terminal.
    fn keys<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        keys: &[&str],
    ) -> Fut<'a, Result<Value, CallError>>;
    /// `terminal.label`: patch a terminal's labels.
    fn label<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        labels: &BTreeMap<String, String>,
    ) -> Fut<'a, Result<Value, CallError>>;
    /// `terminal.keep`: keep or release a finished terminal's record.
    #[allow(dead_code)] // no stage caller yet; the audit's seam shape for later slices
    fn keep<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        keep: bool,
    ) -> Fut<'a, Result<Value, CallError>>;
    /// Whether the core offers `method` — `false` disables its feature.
    fn supports(&self, core: &Client, method: &str) -> bool;
    /// The git runner the work-area, range, check, prune and liveness
    /// passes drive: argv and cwd in, the process result out.
    fn git(&self) -> RefMut<'_, Box<GitRun<'static>>>;
    /// Create a directory tree for a role's files.
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    /// Write a role's file, replacing what is there.
    fn write_file(&self, path: &Path, body: &[u8]) -> io::Result<()>;
    /// Write a role's file with an exact mode (0o600 for a setting, 0o755
    /// for a script). The hub sets the mode after writing; the machine
    /// `chmod`s over `machine.exec`, because `file.write` carries no mode.
    fn write_file_mode(&self, path: &Path, body: &[u8], mode: u32) -> io::Result<()>;
    /// Write an executable role file — a guard shim or git hook —
    /// atomically and with the executable bit.
    fn write_executable(&self, path: &Path, body: &str) -> io::Result<()>;
    /// Read a file the stage wrote for a role back.
    fn read_file(&self, path: &Path) -> io::Result<String>;
    /// Point `to` at `from` with a symlink, so a shared read-only file
    /// (omp's `models.yml`) keeps one copy. A driver without links
    /// says so; the caller then treats the prep as failed.
    fn link_file(&self, from: &Path, to: &Path) -> io::Result<()> {
        let _ = (from, to);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "link_file is not supported",
        ))
    }
    /// The user's home directory on this machine (`$HOME`).
    fn home_dir(&self) -> io::Result<PathBuf> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "home_dir is not supported",
        ))
    }
    /// Point `to` at `from` when `from` exists (returning `Ok(true)`),
    /// creating missing parent directories for `to` and replacing any
    /// previous entry at `to`. When `from` does not exist (including a
    /// dangling symlink), remove any stale entry at `to` and return
    /// `Ok(false)`. Other stat errors propagate cleanly.
    fn link_file_if_exists(&self, from: &Path, to: &Path) -> io::Result<bool> {
        let _ = (from, to);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "link_file_if_exists is not supported",
        ))
    }
    /// Set POSIX permissions on an existing directory (`mode` is octal,
    /// e.g. `0o700`).
    fn set_dir_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        let _ = (path, mode);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "set_dir_mode is not supported",
        ))
    }
    /// Whether this driver reaches another machine. A hub studio's driver
    /// is local; a machine held only over `file.*`/`machine.exec` cannot
    /// set a directory's mode or stat a path, so a caller needing those
    /// (cursor's 0700 tree) branches on this.
    fn is_remote(&self) -> bool {
        false
    }
}

/// Whether a failed RPC means the remote machine line is down (`unavailable`).
pub(crate) fn is_line_down_call_error(err: &CallError) -> bool {
    matches!(
        err,
        CallError::Rpc(rpc) if rpc.is_kind(hc_proto::jsonrpc::error_kind::UNAVAILABLE)
    )
}

/// The git runner shared by a [`LocalDriver`] and the
/// [`crate::daemon::Stage`] whose field the check and liveness tests
/// replace.
pub type SharedGit = Rc<RefCell<Box<GitRun<'static>>>>;

/// A fresh git runner, `real_git` live.
pub fn shared_git() -> SharedGit {
    Rc::new(RefCell::new(Box::new(real_git)))
}

/// A driver for a studio whose roles run on another machine (`host-b`):
/// `terminal.run` carries `on: "<machine>"`, and the answer's address —
/// its record's own `t7`, or already the core's `host-b/t7` — is
/// qualified so every later call (`get`, `read`, `send`, `keys`,
/// `label`, `kill`, `rm`, `keep`) addresses it there. Those later
/// calls need no `on`: the hub core routes a `machine/t7` address by its
/// prefix (audit §2.1), which is exactly what [`LocalDriver`] passes
/// through, so they delegate unchanged.
///
/// The machine's own files are reached the same way through
/// [`MachineDriver::write_file`] and friends (B4 slice 4): `file.write{on}`
/// and `file.read{on}` to the machine path, a `mkdir -p` through
/// `machine.exec` for [`create_dir_all`](MachineDriver::create_dir_all),
/// and a `chmod 0755` after a write because `file.write` carries no mode.
/// A missing file reads as `None`, not an error.
pub struct HcRemoteDriver {
    machine: String,
    inner: LocalDriver,
    /// The stage's `machine.exec` bridge; git, base discovery, the clone
    /// and the `mkdir`/`chmod` steps run through it on the machine.
    exec: crate::remote_git::ExecBridge,
    /// The stage's `file.read`/`file.write` bridge, for a role's files.
    files: crate::remote_git::FileBridge,
    /// The machine git runner, built on first use from the bridge and
    /// cached, so one driver reuses it.
    remote_git: RefCell<Option<Box<GitRun<'static>>>>,
}

impl HcRemoteDriver {
    /// A remote driver whose git, base discovery, clone and role files run
    /// on the machine, given the stage's shared git runner and its
    /// `machine.exec` and `file.*` bridges.
    pub fn with_bridges(
        machine: impl Into<String>,
        git: SharedGit,
        exec: crate::remote_git::ExecBridge,
        files: crate::remote_git::FileBridge,
    ) -> HcRemoteDriver {
        HcRemoteDriver {
            machine: machine.into(),
            inner: LocalDriver::with_git(git),
            exec,
            files,
            remote_git: RefCell::new(None),
        }
    }

    /// A remote driver for a caller that only drives git, base discovery
    /// and the clone (the liveness and prune paths, whose git runs on the
    /// machine). Its file methods refuse: a role's files are reached only
    /// by [`with_bridges`](Self::with_bridges), never quietly written to
    /// the hub through this one.
    pub fn with_exec(
        machine: impl Into<String>,
        git: SharedGit,
        exec: crate::remote_git::ExecBridge,
    ) -> HcRemoteDriver {
        let files: crate::remote_git::FileBridge =
            Arc::new(|_| Err(crate::remote_git::ExecError::Rpc("git-only driver".into())));
        HcRemoteDriver::with_bridges(machine, git, exec, files)
    }

    /// An owned machine git runner, for a caller that needs the runner to
    /// outlive a borrow — the liveness pass, whose `Evidence` sampling
    /// runs across a `RefCell` borrow.
    pub(crate) fn owned_git(&self) -> Box<GitRun<'static>> {
        Arc::new(crate::remote_git::RemoteGit::new(
            self.machine.clone(),
            self.exec.clone(),
            crate::remote_git::git_timeout_secs(),
        ))
        .runner()
    }
}

/// `machine/t7` from a core's raw `t7`, or the record as the core
/// already qualified it.
fn qualified(machine: &str, address: &str) -> String {
    if address.contains('/') {
        address.to_string()
    } else {
        format!("{machine}/{address}")
    }
}

impl MachineDriver for HcRemoteDriver {
    fn run<'a>(
        &self,
        core: &'a Client,
        params: RunParams,
    ) -> Fut<'a, Result<RunResult, CallError>> {
        let mut params = params;
        params.on = Some(self.machine.clone());
        let machine = self.machine.clone();
        Box::pin(async move {
            let mut result = core.terminal_run(params).await?;
            result.terminal.address = qualified(&machine, &result.terminal.address);
            Ok(result)
        })
    }

    fn get<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Terminal, CallError>> {
        self.inner.get(core, terminal)
    }

    fn kill<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Terminal, CallError>> {
        self.inner.kill(core, terminal)
    }

    fn rm<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Value, CallError>> {
        self.inner.rm(core, terminal)
    }

    fn read<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<ReadResult, CallError>> {
        self.inner.read(core, terminal)
    }

    fn send<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        text: &str,
    ) -> Fut<'a, Result<Value, CallError>> {
        self.inner.send(core, terminal, text)
    }

    fn send_handle(&self, core: &Client) -> SendHandle {
        self.inner.send_handle(core)
    }

    fn keys<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        keys: &[&str],
    ) -> Fut<'a, Result<Value, CallError>> {
        self.inner.keys(core, terminal, keys)
    }

    fn label<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        labels: &BTreeMap<String, String>,
    ) -> Fut<'a, Result<Value, CallError>> {
        self.inner.label(core, terminal, labels)
    }

    fn keep<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        keep: bool,
    ) -> Fut<'a, Result<Value, CallError>> {
        self.inner.keep(core, terminal, keep)
    }

    fn supports(&self, core: &Client, method: &str) -> bool {
        self.inner.supports(core, method)
    }

    fn git(&self) -> RefMut<'_, Box<GitRun<'static>>> {
        // Git runs on the machine through `machine.exec{on}`, behind the
        // stage's git seam.
        let mut slot = self.remote_git.borrow_mut();
        if slot.is_none() {
            let remote = Arc::new(crate::remote_git::RemoteGit::new(
                self.machine.clone(),
                self.exec.clone(),
                crate::remote_git::git_timeout_secs(),
            ));
            *slot = Some(remote.runner());
        }
        RefMut::map(slot, |slot| slot.as_mut().expect("just built"))
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        // `file.write` makes a missing folder for the file it writes, but a
        // bare directory (a role's `bin/` before its shims) needs `mkdir -p`
        // on the machine.
        self.exec_argv(&["mkdir", "-p", &path.to_string_lossy()])
    }

    fn write_file(&self, path: &Path, body: &[u8]) -> io::Result<()> {
        let params = hc_proto::file::FileWriteParams::new(
            Some(self.machine.clone()),
            path.to_string_lossy().into_owned(),
            body,
        );
        match (self.files)(crate::remote_git::FileRequest::Write(params)) {
            Ok(crate::remote_git::FileAnswer::Write(_)) => Ok(()),
            Ok(_) => Err(io::Error::other("file.write answered a read")),
            Err(e) => Err(crate::remote_git::file_io(&e)),
        }
    }

    fn write_file_mode(&self, path: &Path, body: &[u8], mode: u32) -> io::Result<()> {
        // `file.write` has no mode: write it, then `chmod` on the machine.
        self.write_file(path, body)?;
        self.exec_argv(&["chmod", &format!("{mode:04o}"), &path.to_string_lossy()])
    }

    fn write_executable(&self, path: &Path, body: &str) -> io::Result<()> {
        // `file.write` has no mode: write it, then `chmod 0755` on the
        // machine, exactly as the local driver sets the bit after writing.
        self.write_file(path, body.as_bytes())?;
        self.exec_argv(&["chmod", "0755", &path.to_string_lossy()])
    }

    fn link_file(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.exec_argv(&["ln", "-sfn", &from.to_string_lossy(), &to.to_string_lossy()])?;
        self.exec_argv(&["test", "-e", &to.to_string_lossy()])
    }

    fn home_dir(&self) -> io::Result<PathBuf> {
        let stdout = self.exec_stdout(&["sh", "-c", r#"printf %s "$HOME""#])?;
        let home = stdout.trim_end_matches(['\r', '\n']);
        if home.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "remote HOME is unset or empty",
            ));
        }
        Ok(PathBuf::from(home))
    }

    fn link_file_if_exists(&self, from: &Path, to: &Path) -> io::Result<bool> {
        let from_q = crate::runners::claude::sh_quote(&from.to_string_lossy());
        let to_q = crate::runners::claude::sh_quote(&to.to_string_lossy());
        let script = format!(
            "if test -e {from_q}; then mkdir -p \"$(dirname {to_q})\" && ln -sfn {from_q} {to_q} && printf 1; else rm -f {to_q} && printf 0; fi"
        );
        let stdout = self.exec_stdout(&["sh", "-c", &script])?;
        match stdout.trim() {
            "1" => Ok(true),
            "0" => Ok(false),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected link_file_if_exists output on the machine: {other:?}"),
            )),
        }
    }

    fn set_dir_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        self.exec_argv(&["chmod", &format!("{mode:o}"), &path.to_string_lossy()])
    }

    fn read_file(&self, path: &Path) -> io::Result<String> {
        let params = hc_proto::file::FileReadParams {
            on: Some(self.machine.clone()),
            path: path.to_string_lossy().into_owned(),
            cwd: None,
            offset: None,
            limit: None,
        };
        match (self.files)(crate::remote_git::FileRequest::Read(params)) {
            Ok(crate::remote_git::FileAnswer::Read(r)) => Ok(r.text),
            Ok(_) => Err(io::Error::other("file.read answered a write")),
            Err(e) => Err(crate::remote_git::file_io(&e)),
        }
    }

    fn is_remote(&self) -> bool {
        true
    }
}

impl HcRemoteDriver {
    /// One `machine.exec{on}` of `argv`, its exit code checked and UTF-8
    /// stdout returned. Nonzero exit, timeout, truncation, or invalid
    /// output is an `io::Error`.
    fn exec_stdout(&self, argv: &[&str]) -> io::Result<String> {
        let params = hc_proto::exec::ExecParams {
            on: Some(self.machine.clone()),
            argv: argv.iter().map(|a| a.to_string()).collect(),
            timeout: Some(crate::remote_git::git_timeout_secs()),
            ..Default::default()
        };
        match (self.exec)(params) {
            Ok(out) if out.timed_out => Err(io::Error::other(format!(
                "{} timed out on the machine",
                argv[0]
            ))),
            Ok(out) if out.code.unwrap_or(-1) == 0 => {
                if out.truncated {
                    return Err(io::Error::other(format!(
                        "{} stdout truncated on the machine",
                        argv[0]
                    )));
                }
                out.stdout_text().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{} returned non-UTF-8 stdout on the machine", argv[0]),
                    )
                })
            }
            Ok(out) => Err(io::Error::other(format!(
                "{} failed on the machine: {}",
                argv[0],
                out.stderr_text().unwrap_or_default().trim()
            ))),
            Err(e) => Err(crate::remote_git::file_io(&e)),
        }
    }

    /// One `machine.exec{on}` of `argv`, discarding stdout.
    fn exec_argv(&self, argv: &[&str]) -> io::Result<()> {
        self.exec_stdout(argv).map(|_| ())
    }

    /// Probe the machine's shared `backlot` binary (`.../remote/bin/backlot`)
    /// against this build's exact `version_text()` over `machine.exec{on}`.
    #[allow(dead_code)]
    pub(crate) async fn probe_backlot(
        &self,
        core: &Client,
        known_state_dir: Option<&str>,
        known_worker_dir: Option<&str>,
    ) -> Result<(crate::machine_backlot::Handshake, Option<String>), crate::cli::Fail> {
        crate::machine_backlot::handshake(
            core,
            &self.machine,
            &crate::version::version_text(),
            known_state_dir,
            known_worker_dir,
        )
        .await
    }
}

/// Today's driver: every call on this host, exactly as before the seam.
pub struct LocalDriver {
    git: SharedGit,
}

impl LocalDriver {
    /// A driver with a fresh `real_git` runner.
    pub fn new() -> LocalDriver {
        LocalDriver { git: shared_git() }
    }

    /// A driver whose git runner is shared with a [`crate::daemon::Stage`].
    pub fn with_git(git: SharedGit) -> LocalDriver {
        LocalDriver { git }
    }
}

impl Default for LocalDriver {
    fn default() -> LocalDriver {
        LocalDriver::new()
    }
}

fn terminal_params(terminal: &str) -> TerminalParams {
    TerminalParams {
        terminal: terminal.to_string(),
        caller: None,
    }
}

impl MachineDriver for LocalDriver {
    fn run<'a>(
        &self,
        core: &'a Client,
        params: RunParams,
    ) -> Fut<'a, Result<RunResult, CallError>> {
        Box::pin(core.terminal_run(params))
    }

    fn get<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Terminal, CallError>> {
        Box::pin(core.terminal_get(terminal_params(terminal)))
    }

    fn kill<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Terminal, CallError>> {
        Box::pin(core.terminal_kill(terminal_params(terminal)))
    }

    fn rm<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<Value, CallError>> {
        let params = json!({ "terminal": terminal });
        Box::pin(core.call("terminal.rm", Some(params)))
    }

    fn read<'a>(&self, core: &'a Client, terminal: &str) -> Fut<'a, Result<ReadResult, CallError>> {
        let params = ReadParams {
            terminal: terminal.to_string(),
            lines: 0,
            caller: None,
        };
        Box::pin(core.terminal_read(params))
    }

    fn send<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        text: &str,
    ) -> Fut<'a, Result<Value, CallError>> {
        let params = json!({ "terminal": terminal, "text": text });
        Box::pin(core.call("terminal.send", Some(params)))
    }

    fn send_handle(&self, core: &Client) -> SendHandle {
        let core = core.clone();
        Arc::new(move |terminal: String, text: String, deadline: Duration| {
            let core = core.clone();
            Box::pin(async move {
                let params = json!({ "terminal": terminal, "text": text });
                core.call_timeout("terminal.send", Some(params), deadline)
                    .await
            })
        })
    }

    fn keys<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        keys: &[&str],
    ) -> Fut<'a, Result<Value, CallError>> {
        let params = json!({ "terminal": terminal, "keys": keys });
        Box::pin(core.call("terminal.keys", Some(params)))
    }

    fn label<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        labels: &BTreeMap<String, String>,
    ) -> Fut<'a, Result<Value, CallError>> {
        let params = json!({ "terminal": terminal, "labels": labels });
        Box::pin(core.call("terminal.label", Some(params)))
    }

    fn keep<'a>(
        &self,
        core: &'a Client,
        terminal: &str,
        keep: bool,
    ) -> Fut<'a, Result<Value, CallError>> {
        let params = json!({ "terminal": terminal, "keep": keep });
        Box::pin(core.call("terminal.keep", Some(params)))
    }

    fn supports(&self, core: &Client, method: &str) -> bool {
        core.explain_unavailable(method).is_none()
    }

    fn git(&self) -> RefMut<'_, Box<GitRun<'static>>> {
        self.git.borrow_mut()
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    fn write_file(&self, path: &Path, body: &[u8]) -> io::Result<()> {
        std::fs::write(path, body)
    }

    fn write_file_mode(&self, path: &Path, body: &[u8], mode: u32) -> io::Result<()> {
        std::fs::write(path, body)?;
        set_path_mode(path, mode)
    }

    fn write_executable(&self, path: &Path, body: &str) -> io::Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&tmp, path)
    }

    fn link_file(&self, from: &Path, to: &Path) -> io::Result<()> {
        if !from.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} does not exist", from.display()),
            ));
        }
        replace_with_symlink(from, to)
    }

    fn home_dir(&self) -> io::Result<PathBuf> {
        home_from_env(std::env::var_os("HOME"))
    }

    fn link_file_if_exists(&self, from: &Path, to: &Path) -> io::Result<bool> {
        match std::fs::metadata(from) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                remove_link_target(to)?;
                return Ok(false);
            }
            Err(e) => return Err(e),
        }
        if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        replace_with_symlink(from, to)?;
        Ok(true)
    }

    fn set_dir_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        set_path_mode(path, mode)
    }

    fn read_file(&self, path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }
}

#[allow(dead_code)] // used by LocalDriver::home_dir and its unit tests
fn home_from_env(value: Option<std::ffi::OsString>) -> io::Result<PathBuf> {
    match value {
        Some(home) if !home.is_empty() => Ok(PathBuf::from(home)),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "HOME is unset or empty",
        )),
    }
}

fn set_path_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

fn remove_link_target(to: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        match std::fs::symlink_metadata(to) {
            Ok(_) => std::fs::remove_file(to)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    #[cfg(not(unix))]
    {
        match std::fs::remove_file(to) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn replace_with_symlink(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        remove_link_target(to)?;
        std::os::unix::fs::symlink(from, to)
    }
    #[cfg(not(unix))]
    {
        std::fs::copy(from, to).map(|_| ())
    }
}

#[cfg(test)]
#[path = "driver_tests.rs"]
mod tests;
