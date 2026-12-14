//! Durable file helpers shared by the ledger store, design documents,
//! the server lock files, and studio migration: an atomic replacement
//! through a synced temp file and rename, followed by a parent-directory
//! sync so a crash cannot lose the rename or a newly created directory
//! entry.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
static DIR_SYNC_UNSUPPORTED_WARNED: Once = Once::new();

struct TempCleanup(Option<PathBuf>);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Atomically replace `dest` with `bytes`.
pub(crate) fn write_atomic(dest: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_mode(dest, bytes, 0o666)
}

/// Like [`write_atomic`], with an explicit Unix creation mode. The mode
/// is filtered by the process umask, exactly as a plain file creation.
pub(crate) fn write_atomic_mode(dest: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let parent = dest.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing destination parent directory",
        )
    })?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    create_dir_all_synced(parent)?;
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let pid = std::process::id();
    let (tmp, mut file) = {
        let mut opened = None;
        for _ in 0..64 {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".tmp-{pid}-{n}"));
            match opts.open(&candidate) {
                Ok(file) => {
                    opened = Some((candidate, file));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        opened.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not allocate a unique temporary file",
            )
        })?
    };
    let mut guard = TempCleanup(Some(tmp.clone()));
    {
        #[cfg(test)]
        let partial = test_support::take_write_failure(dest);
        #[cfg(not(test))]
        let partial: Option<usize> = None;
        if let Some(limit) = partial {
            let upto = limit.min(bytes.len());
            file.write_all(&bytes[..upto])?;
            return Err(io::Error::other("injected atomic write failure"));
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
    }
    fs::rename(&tmp, dest)?;
    guard.0 = None;
    sync_parent_dir(dest)
}

/// Create `dir` and its missing ancestors, syncing each new entry's
/// parent directory so the created tree survives a crash.
pub(crate) fn create_dir_all_synced(dir: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut current = Some(dir);
    while let Some(path) = current {
        if path.as_os_str().is_empty() {
            break;
        }
        match fs::symlink_metadata(path) {
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                missing.push(path.to_path_buf());
                current = path.parent();
            }
            Err(e) => return Err(e),
        }
    }
    fs::create_dir_all(dir)?;
    for path in missing.iter().rev() {
        sync_parent_dir(path)?;
    }
    Ok(())
}

/// Open the directory containing `path` and fsync it. An unsupported
/// directory fsync (the explicit `InvalidInput` / `EINVAL` class only)
/// is logged once and ignored; every other error is returned.
pub(crate) fn sync_parent_dir(path: &Path) -> io::Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    sync_dir(parent)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    if test_support::parent_open_failure() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "injected parent directory open failure",
        ));
    }
    let file = OpenOptions::new().read(true).open(dir)?;
    let result = match injected_sync_error() {
        Some(err) => Err(err),
        None => file.sync_all(),
    };
    match result {
        Ok(()) => {
            record_parent_sync(dir);
            Ok(())
        }
        Err(err) if unsupported_dir_sync(&err) => {
            warn_unsupported_dir_sync();
            record_parent_sync(dir);
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn unsupported_dir_sync(err: &io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::EINVAL) {
        return true;
    }
    err.kind() == io::ErrorKind::InvalidInput
}

fn warn_unsupported_dir_sync() {
    DIR_SYNC_UNSUPPORTED_WARNED.call_once(|| {
        eprintln!(
            "backlot: directory fsync is unsupported here; rename durability depends on the filesystem"
        );
    });
}

#[cfg(test)]
fn injected_sync_error() -> Option<io::Error> {
    test_support::parent_sync_failure().map(io::Error::from)
}

#[cfg(not(test))]
fn injected_sync_error() -> Option<io::Error> {
    None
}

#[cfg(test)]
fn record_parent_sync(path: &Path) {
    test_support::record_parent_sync(path);
}

#[cfg(not(test))]
fn record_parent_sync(_: &Path) {}

#[cfg(test)]
pub(crate) mod test_support {
    use std::cell::RefCell;
    use std::io;
    use std::path::{Path, PathBuf};

    #[derive(Default)]
    struct Hooks {
        parent_syncs: Vec<PathBuf>,
        fail_parent_open: bool,
        fail_parent_sync: Option<io::ErrorKind>,
        fail_write: Option<(PathBuf, usize)>,
    }

    std::thread_local! {
        static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
    }

    /// Installs a fresh set of hooks for the current test thread and
    /// clears them on drop.
    pub(crate) struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            HOOKS.with(|hooks| *hooks.borrow_mut() = None);
        }
    }

    pub(crate) fn install() -> Guard {
        HOOKS.with(|hooks| *hooks.borrow_mut() = Some(Hooks::default()));
        Guard
    }

    pub(crate) fn record_parent_sync(path: &Path) {
        HOOKS.with(|hooks| {
            if let Some(hooks) = hooks.borrow_mut().as_mut() {
                hooks.parent_syncs.push(path.to_path_buf());
            }
        });
    }

    pub(crate) fn parent_syncs() -> Vec<PathBuf> {
        HOOKS.with(|hooks| {
            hooks
                .borrow()
                .as_ref()
                .map(|hooks| hooks.parent_syncs.clone())
                .unwrap_or_default()
        })
    }

    pub(crate) fn fail_parent_open() {
        HOOKS.with(|hooks| {
            if let Some(hooks) = hooks.borrow_mut().as_mut() {
                hooks.fail_parent_open = true;
            }
        });
    }

    pub(crate) fn parent_open_failure() -> bool {
        HOOKS.with(|hooks| {
            hooks
                .borrow()
                .as_ref()
                .is_some_and(|hooks| hooks.fail_parent_open)
        })
    }

    pub(crate) fn fail_parent_sync(kind: io::ErrorKind) {
        HOOKS.with(|hooks| {
            if let Some(hooks) = hooks.borrow_mut().as_mut() {
                hooks.fail_parent_sync = Some(kind);
            }
        });
    }

    pub(crate) fn parent_sync_failure() -> Option<io::ErrorKind> {
        HOOKS.with(|hooks| {
            hooks
                .borrow()
                .as_ref()
                .and_then(|hooks| hooks.fail_parent_sync)
        })
    }

    pub(crate) fn fail_write_at(path: &Path, after: usize) {
        HOOKS.with(|hooks| {
            if let Some(hooks) = hooks.borrow_mut().as_mut() {
                hooks.fail_write = Some((path.to_path_buf(), after));
            }
        });
    }

    pub(crate) fn take_write_failure(dest: &Path) -> Option<usize> {
        HOOKS.with(|hooks| {
            let mut hooks = hooks.borrow_mut();
            let hooks = hooks.as_mut()?;
            if hooks
                .fail_write
                .as_ref()
                .is_some_and(|(path, _)| path == dest)
            {
                hooks.fail_write.take().map(|(_, after)| after)
            } else {
                None
            }
        })
    }
}
