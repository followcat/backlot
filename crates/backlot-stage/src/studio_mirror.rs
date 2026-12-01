//! B4 slice 4: the studio mirror a machine role reads.
//!
//! A machine role lives on its machine and cannot read the hub's studio
//! directory, so whenever the stage gives it a path under the hub studio
//! dir it first writes that file to the same relative path under a small
//! read-only mirror at `<machine base>/studio/`, then names the mirror
//! path. Only the files actually named are copied — the requirement
//! version, the design, the plans, a task's acceptance list, a delivered
//! message or report, the repo-notes snapshot — never the whole studio
//! dir, never `events.jsonl`, never state or credentials.
//!
//! The hub stays the single source of truth: the mirror is written
//! (overwritten) on the way out and is never read back.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::driver::MachineDriver;

/// A machine studio's read-only studio mirror, `<machine base>/studio/`.
pub(crate) struct StudioMirror<'a> {
    driver: &'a dyn MachineDriver,
    root: PathBuf,
}

impl<'a> StudioMirror<'a> {
    /// The mirror for a studio whose machine base is `base`.
    pub(crate) fn new(driver: &'a dyn MachineDriver, base: &Path) -> StudioMirror<'a> {
        StudioMirror {
            driver,
            root: base.join("studio"),
        }
    }

    /// The mirror root as the role spells it.
    pub(crate) fn root_str(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    /// Copy the hub file `hub` to `rel` under the mirror (creating a
    /// missing folder) and answer the mirror path as the role spells it.
    pub(crate) fn copy(&self, hub: &Path, rel: &str) -> io::Result<String> {
        if !mirrorable(rel) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("not a studio file a role reads: {rel}"),
            ));
        }
        if std::fs::symlink_metadata(hub)?.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("a symlink is never mirrored: {rel}"),
            ));
        }
        let dest = self.root.join(rel);
        if let Some(parent) = dest.parent() {
            self.driver.create_dir_all(parent)?;
        }
        let body = std::fs::read(hub)?;
        self.driver.write_file(&dest, &body)?;
        Ok(dest.to_string_lossy().into_owned())
    }

    /// [`copy`](Self::copy) when the hub file exists, `None` when it does
    /// not — the one case a named-but-absent file is skipped rather than
    /// failing the launch.
    pub(crate) fn copy_if_present(&self, hub: &Path, rel: &str) -> io::Result<Option<String>> {
        match std::fs::symlink_metadata(hub) {
            Ok(m) if m.is_file() => self.copy(hub, rel).map(Some),
            _ => Ok(None),
        }
    }
}

/// The studio folders whose files a role is pointed at, plus the
/// repo-notes snapshot. Everything else in the studio dir — the ledger,
/// state, permits, prompts of other roles — never leaves the hub.
///
/// `attention` and `checks` are here because a notice body names a saved
/// screen (`attention/<seq>.txt`) or a check log (`checks/<n>.log`) that a
/// machine role cannot read from the hub (B4 slice 5); the file is mirrored
/// before the notice is delivered and the body names the mirror path.
const MIRRORED_DIRS: &[&str] = &[
    "req",
    "design",
    "plan",
    "tasks",
    "messages",
    "reports",
    "attention",
    "checks",
];

/// Whether `rel` may be copied to the mirror: a plain relative path (no
/// root, no `..`, no `.`) under one of [`MIRRORED_DIRS`], or exactly
/// `repo-notes.md`. A path from the ledger is checked here so a bad one
/// can never write outside `<base>/studio/` on the machine.
pub(crate) fn mirrorable(rel: &str) -> bool {
    let path = Path::new(rel);
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(n) => match n.to_str() {
                Some(n) => parts.push(n),
                None => return false,
            },
            _ => return false,
        }
    }
    match parts.as_slice() {
        ["repo-notes.md"] => true,
        [dir, _, ..] => MIRRORED_DIRS.contains(dir),
        _ => false,
    }
}
