//! The verdict horizon: the upgrade boundary before which historic
//! reviews do not owe the producer a `verdict` notice. The first
//! verdict-aware pass over a real studio ledger writes it once — the
//! ledger head when reviews already exist, or 0 before the first
//! review — and later passes read it unchanged.

use std::fs;
use std::io;
use std::path::Path;

use backlot_model::state::StudioState;

pub(crate) const FILE: &str = "verdict-horizon";

/// Write the horizon through a same-directory temp file and rename,
/// so a reader never sees a partial file.
fn write_horizon(path: &Path, horizon: u64) -> io::Result<()> {
    let tmp = path.with_file_name(format!(".{FILE}.tmp-{}", std::process::id()));
    fs::write(&tmp, format!("{horizon}\n"))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// The horizon for this studio. Directories without `events.jsonl`
/// are pure test inputs, not studio ledgers: they write nothing and
/// behave as fresh. A missing horizon in a real studio initializes
/// once; a crash before the rename simply initializes again from the
/// ledger visible to that later pass.
pub(crate) fn horizon(state: &StudioState, dir: &Path) -> u64 {
    let path = dir.join(FILE);
    match fs::read_to_string(&path) {
        Ok(text) => return text.trim().parse().unwrap_or(state.last_seq),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return state.last_seq,
        _ => {}
    }
    if !dir.join("events.jsonl").is_file() {
        return 0;
    }
    let initial = if state.tasks.values().any(|t| !t.reviews.is_empty()) {
        state.last_seq
    } else {
        0
    };
    let _ = write_horizon(&path, initial);
    initial
}
