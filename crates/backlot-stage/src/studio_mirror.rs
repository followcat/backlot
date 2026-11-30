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
use std::path::{Path, PathBuf};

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
        match std::fs::metadata(hub) {
            Ok(m) if m.is_file() => self.copy(hub, rel).map(Some),
            _ => Ok(None),
        }
    }
}
