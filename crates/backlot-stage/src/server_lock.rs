//! Exclusive `server.lock`, liveness lease, and `server-pointer.json` tombstones
//! for single-server mode (`backlot server`).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::cli::Fail;
use crate::store;

/// Default `hc` session managed by `backlot server`.
pub(crate) const DEFAULT_SESSION: &str = "backlot";
/// Advisory `flock(2)` file under the server state directory.
pub(crate) const LOCK_FILE: &str = "server.lock";
/// Human-readable liveness lease refreshed by a running `backlot-server`.
pub(crate) const LEASE_FILE: &str = "server-lease.json";
/// Tombstone written into each retired legacy `<core_id>` directory.
pub const POINTER_FILE: &str = "server-pointer.json";
/// Lease refresh cadence while the daemon loop runs.
pub(crate) const LEASE_RENEW_MS: u64 = 5_000;
/// Advertised lease TTL in `server-lease.json` (advisory; OS `flock` governs liveness).
pub(crate) const LEASE_TTL_MS: u64 = 20_000;

/// Metadata persisted in `server-lease.json` (and initially in `server.lock`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ServerLease {
    pub(crate) pid: u32,
    pub(crate) session: String,
    pub(crate) base: String,
    pub(crate) started_ms: u64,
    pub(crate) renewed_ms: u64,
    pub(crate) ttl_ms: u64,
}

/// Tombstone left in each retired `<core_id>` directory after `server adopt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerPointer {
    pub version: u32,
    pub core_id: String,
    pub session: String,
    pub server_dir: String,
    pub adopted_ms: u64,
}

/// Information about an active `backlot-server` holding `server.lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningServer {
    pub(crate) base: PathBuf,
    pub(crate) session: String,
    pub(crate) pid: Option<u32>,
}

/// Held exclusive lock + liveness lease for `backlot server run`.
pub struct ServerLockGuard {
    file: File,
    base: PathBuf,
    lease: ServerLease,
    last_renew: Instant,
}

impl ServerLockGuard {
    /// Acquire `server.lock` exclusively (non-blocking) and publish `server-lease.json`.
    pub fn acquire_for_env(vars: &BTreeMap<String, String>, session: &str) -> Result<Self, String> {
        Self::acquire(&server_dir(vars), session).map_err(|e| format!("{e:?}"))
    }

    pub(crate) fn acquire(base: &Path, session: &str) -> Result<Self, Fail> {
        crate::fsutil::create_dir_all_synced(base).map_err(|e| {
            Fail::refused(format!("create server state dir {}: {e}", base.display()))
        })?;
        let lock_path = base.join(LOCK_FILE);
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| Fail::refused(format!("open {}: {e}", lock_path.display())))?;

        if !try_flock(&file, true)? {
            let srv = read_running_from_dir(base);
            return Err(running_server_refusal(&srv));
        }

        let now = now_ms();
        let lease = ServerLease {
            pid: std::process::id(),
            session: session.to_string(),
            base: base.to_string_lossy().into_owned(),
            started_ms: now,
            renewed_ms: now,
            ttl_ms: LEASE_TTL_MS,
        };
        write_lock_metadata(&mut file, &lease, &lock_path)?;
        write_lease_file(base, &lease)?;

        Ok(Self {
            file,
            base: base.to_path_buf(),
            lease,
            last_renew: Instant::now(),
        })
    }

    /// Refresh `server-lease.json` if `LEASE_RENEW_MS` has elapsed; returns `true` when renewed.
    pub(crate) fn refresh_if_due(&mut self) -> bool {
        if self.last_renew.elapsed().as_millis() < u128::from(LEASE_RENEW_MS) {
            return false;
        }
        self.lease.renewed_ms = now_ms();
        if write_lease_file(&self.base, &self.lease).is_ok() {
            self.last_renew = Instant::now();
            return true;
        }
        false
    }

    /// Best-effort expire `server-lease.json` (`ttl_ms = 0`) on clean shutdown before unlock.
    pub(crate) fn expire(&mut self) {
        self.lease.renewed_ms = now_ms();
        self.lease.ttl_ms = 0;
        let _ = write_lease_file(&self.base, &self.lease);
    }

    pub(crate) fn session(&self) -> &str {
        &self.lease.session
    }

    pub(crate) fn pid(&self) -> u32 {
        self.lease.pid
    }

    pub(crate) fn renewed_ms(&self) -> u64 {
        self.lease.renewed_ms
    }

    pub(crate) fn ttl_ms(&self) -> u64 {
        self.lease.ttl_ms
    }

    #[cfg(test)]
    pub(crate) fn force_renew_due_for_test(&mut self) {
        let delta = std::time::Duration::from_millis(LEASE_RENEW_MS + 10);
        if let Some(past) = Instant::now().checked_sub(delta) {
            self.last_renew = past;
        } else {
            std::thread::sleep(delta);
        }
    }
}

impl Drop for ServerLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.base.join(LEASE_FILE));
        let _ = unlock_file(&self.file);
    }
}

/// Directory storing single-server state (`~/.local/state/backlot/server` or `BACKLOT_STATE_DIR`).
pub(crate) fn server_dir(vars: &BTreeMap<String, String>) -> PathBuf {
    pinned_base(vars).unwrap_or_else(|| store::root_dir(vars).join("server"))
}

fn pinned_base(vars: &BTreeMap<String, String>) -> Option<PathBuf> {
    store::env_nonempty(vars, "BACKLOT_STATE_DIR").map(PathBuf::from)
}

/// `true` when `dir` holds a retired `server-pointer.json` tombstone.
pub(crate) fn is_pointer_dir(dir: &Path) -> bool {
    dir.join(POINTER_FILE).is_file()
}

/// Parse a serialized `server-pointer.json` document if valid.
pub fn parse_pointer(text: &str) -> Option<ServerPointer> {
    serde_json::from_str(text).ok()
}

/// Read `dir/server-pointer.json` if present and valid.
pub fn read_pointer(dir: &Path) -> Option<ServerPointer> {
    let text = fs::read_to_string(dir.join(POINTER_FILE)).ok()?;
    parse_pointer(&text)
}

/// Shell command reading `server-pointer.json` for `core_id` on a host
/// (pinned `BACKLOT_STATE_DIR`, else `${XDG_STATE_HOME:-$HOME/.local/state}/backlot/<sanitized>`).
pub fn pointer_probe_command(core_id: &str) -> String {
    let sanitized = store::sanitize(core_id);
    format!(
        "if [ -n \"${{BACKLOT_STATE_DIR:-}}\" ] && [ -f \"$BACKLOT_STATE_DIR/{POINTER_FILE}\" ]; then cat \"$BACKLOT_STATE_DIR/{POINTER_FILE}\"; elif [ -f \"${{XDG_STATE_HOME:-$HOME/.local/state}}/backlot/{sanitized}/{POINTER_FILE}\" ]; then cat \"${{XDG_STATE_HOME:-$HOME/.local/state}}/backlot/{sanitized}/{POINTER_FILE}\"; fi"
    )
}

/// Atomically write `dir/server-pointer.json`.
pub(crate) fn write_pointer(dir: &Path, ptr: &ServerPointer) -> Result<(), Fail> {
    crate::fsutil::create_dir_all_synced(dir)
        .map_err(|e| Fail::refused(format!("create core dir {}: {e}", dir.display())))?;
    let json = serde_json::to_string_pretty(ptr)
        .map_err(|e| Fail::refused(format!("encode {POINTER_FILE}: {e}")))?;
    atomic_write(&dir.join(POINTER_FILE), format!("{json}\n").as_bytes())
}

/// Return a retired `server-pointer.json` if `BACKLOT_STATE_DIR` or `core_id` points to one.
pub fn check_retired_core(
    vars: &BTreeMap<String, String>,
    core_id: Option<&str>,
) -> Option<ServerPointer> {
    if let Some(pinned) = pinned_base(vars)
        && let Some(ptr) = read_pointer(&pinned)
    {
        return Some(ptr);
    }
    if let Some(id) = core_id {
        let dir = store::root_dir(vars).join(store::sanitize(id));
        if let Some(ptr) = read_pointer(&dir) {
            return Some(ptr);
        }
    }
    None
}

/// What probing one directory's `server.lock` concluded. `Unknown` is
/// not "no server": the probe itself failed, so callers fail closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServerLockState {
    Running(RunningServer),
    NotRunning,
    Unknown(String),
}

/// Return `true` iff a live `backlot-server` holds `server.lock` on this machine for `session`.
pub fn running_server_session_matches(vars: &BTreeMap<String, String>, session: &str) -> bool {
    if let Some(pinned) = pinned_base(vars)
        && let ServerLockState::Running(srv) = probe_running_in_dir(&pinned)
    {
        return srv.session == session;
    }
    matches!(
        probe_running_in_dir(&store::root_dir(vars).join("server")),
        ServerLockState::Running(srv) if srv.session == session
    )
}

/// Probe whether a live `backlot-server` holds `server.lock` on this machine.
pub(crate) fn running_server(
    vars: &BTreeMap<String, String>,
) -> Result<Option<RunningServer>, Fail> {
    let mut candidates = vec![store::root_dir(vars).join("server")];
    if let Some(pinned) = pinned_base(vars)
        && !candidates.contains(&pinned)
    {
        candidates.push(pinned);
    }
    for dir in candidates {
        match probe_running_in_dir(&dir) {
            ServerLockState::Running(srv) => return Ok(Some(srv)),
            ServerLockState::NotRunning => {}
            ServerLockState::Unknown(cause) => {
                return Err(Fail::refused(format!(
                    "cannot probe {} in {}: {cause}",
                    LOCK_FILE,
                    dir.display()
                )));
            }
        }
    }
    Ok(None)
}

fn probe_running_in_dir(dir: &Path) -> ServerLockState {
    let lock_path = dir.join(LOCK_FILE);
    let file = match File::open(&lock_path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return ServerLockState::NotRunning;
        }
        Err(e) => {
            return ServerLockState::Unknown(format!("{}: {e}", lock_path.display()));
        }
    };
    match try_flock(&file, false) {
        Ok(true) => {
            // Lock is unheld: previous server exited or was killed; stale lease is ignored.
            let _ = unlock_file(&file);
            ServerLockState::NotRunning
        }
        Ok(false) => ServerLockState::Running(read_running_from_dir(dir)),
        Err(e) => ServerLockState::Unknown(e.message().to_string()),
    }
}

/// Exact single-line refusal when a second server run collides with an active server.
pub(crate) fn running_server_refusal(srv: &RunningServer) -> Fail {
    match srv.pid {
        Some(pid) => Fail::refused(format!(
            "backlot-server is already running (--session {}, pid {pid})",
            srv.session
        )),
        None => Fail::refused(format!(
            "backlot-server is already running (--session {})",
            srv.session
        )),
    }
}

/// Exact single-line refusal for `backlot stage start|run` when single-server mode is active
/// or the core was retired by `server adopt`.
pub(crate) fn refuse_if_server_or_retired(
    vars: &BTreeMap<String, String>,
    core_id: Option<&str>,
) -> Result<(), Fail> {
    if let Some(ptr) = check_retired_core(vars, core_id) {
        return Err(Fail::refused(format!(
            "managed by backlot-server (--session {})",
            ptr.session
        )));
    }
    if let Some(srv) = running_server(vars)? {
        return Err(Fail::refused(format!(
            "backlot-server is already running (--session {}); cannot start backlot-stage",
            srv.session
        )));
    }
    Ok(())
}

/// Resolve the base directory for local commands/daemons when `BACKLOT_STATE_DIR` is unset:
/// route to `server/` when this core was retired or `backlot-server` is active; otherwise keep `<root>/<core_id>`.
/// An `Unknown` lock probe refuses instead of guessing.
pub(crate) fn effective_base(
    vars: &BTreeMap<String, String>,
    core_id: &str,
) -> Result<PathBuf, Fail> {
    if let Some(pinned) = pinned_base(vars) {
        return Ok(pinned);
    }
    let root = store::root_dir(vars);
    let core = root.join(store::sanitize(core_id));
    let server = root.join("server");
    if is_pointer_dir(&core) || running_server(vars)?.is_some() {
        return Ok(server);
    }
    if !core.exists()
        && (server.join("studios").exists()
            || server.join("hollywood").exists()
            || server.join("config.toml").exists())
    {
        return Ok(server);
    }
    Ok(core)
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn read_running_from_dir(dir: &Path) -> RunningServer {
    for path in [dir.join(LEASE_FILE), dir.join(LOCK_FILE)] {
        if let Ok(mut f) = File::open(&path) {
            let mut buf = String::new();
            if f.read_to_string(&mut buf).is_ok()
                && let Ok(lease) = serde_json::from_str::<ServerLease>(&buf)
            {
                return RunningServer {
                    base: dir.to_path_buf(),
                    session: lease.session,
                    pid: Some(lease.pid),
                };
            }
        }
    }
    RunningServer {
        base: dir.to_path_buf(),
        session: DEFAULT_SESSION.to_string(),
        pid: None,
    }
}

fn write_lock_metadata(file: &mut File, lease: &ServerLease, path: &Path) -> Result<(), Fail> {
    let payload = serde_json::to_string(lease)
        .map_err(|e| Fail::refused(format!("encode lock metadata: {e}")))?;
    file.set_len(0)
        .and_then(|()| file.seek(SeekFrom::Start(0)))
        .and_then(|_| file.write_all(payload.as_bytes()))
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.flush())
        .map_err(|e| Fail::refused(format!("write {}: {e}", path.display())))
}

fn write_lease_file(base: &Path, lease: &ServerLease) -> Result<(), Fail> {
    let payload = serde_json::to_string_pretty(lease)
        .map_err(|e| Fail::refused(format!("encode lease: {e}")))?;
    atomic_write(&base.join(LEASE_FILE), format!("{payload}\n").as_bytes())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), Fail> {
    crate::fsutil::write_atomic(path, bytes)
        .map_err(|e| Fail::refused(format!("write {}: {e}", path.display())))
}

#[cfg(unix)]
fn try_flock(file: &File, exclusive: bool) -> Result<bool, Fail> {
    use std::os::unix::io::AsRawFd;
    #[cfg(test)]
    if let Some(cause) = self::test_support::flock_error() {
        return Err(Fail::refused(cause));
    }
    let op = if exclusive {
        libc::LOCK_EX | libc::LOCK_NB
    } else {
        libc::LOCK_SH | libc::LOCK_NB
    };
    loop {
        let rc = unsafe { libc::flock(file.as_raw_fd(), op) };
        if rc == 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) || err.raw_os_error() == Some(libc::EAGAIN)
        {
            return Ok(false);
        }
        return Err(Fail::refused(format!("flock {LOCK_FILE}: {err}")));
    }
}

#[cfg(not(unix))]
fn try_flock(_file: &File, _exclusive: bool) -> Result<bool, Fail> {
    Err(Fail::refused("server.lock requires unix flock"))
}

#[cfg(unix)]
fn unlock_file(file: &File) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn unlock_file(_file: &File) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::cell::Cell;

    thread_local! {
        static FLOCK_ERROR: Cell<Option<&'static str>> = const { Cell::new(None) };
    }

    /// Clears the injected flock error when dropped.
    pub(crate) struct Hook;

    impl Drop for Hook {
        fn drop(&mut self) {
            FLOCK_ERROR.with(|e| e.set(None));
        }
    }

    /// Force `try_flock` to fail with `cause` on this thread until the
    /// returned hook drops.
    pub(crate) fn fail_flock(cause: &'static str) -> Hook {
        FLOCK_ERROR.with(|e| e.set(Some(cause)));
        Hook
    }

    pub(crate) fn flock_error() -> Option<&'static str> {
        FLOCK_ERROR.with(Cell::get)
    }
}
