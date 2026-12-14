//! `backlot studio restore <archived-name> [--name <new-name>] [--dry-run]`
//! (L7, M3): bring an archived studio back under `studios/`, finished,
//! so its ledger, `reports/`, `messages/` and history read again and
//! `reopen` works from there. Work areas are not recreated — the
//! studio comes back as the finished thing it was archived as. A name
//! already taken under `studios/` refuses; `--name` renames the copy.
//! The copy lands whole in `<base>/staging/` and only its rename into
//! `studios/<name>` publishes it, so a failed restore leaves no
//! half-populated studio and a retry can take the same name.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::args::Common;
use crate::cli::{Env, Fail};
use crate::{delete_ops, store};

/// What a restore did or (with `--dry-run`) would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RestoreReport {
    pub archived: String,
    pub name: String,
    pub dest: String,
    pub dry_run: bool,
    /// The copy lands under a new name (`--name`).
    pub renamed: bool,
}

impl RestoreReport {
    /// A restore needs the person's confirmation only when it renames
    /// the copy; replacing an existing studio is refused outright.
    pub(crate) fn needs_confirm(&self) -> bool {
        self.renamed
    }
}

/// `backlot studio restore ...` — the user's verb, then the copy.
pub(crate) fn run(
    env: &Env,
    common: &Common,
    archived: &str,
    new_name: Option<&str>,
    dry_run: bool,
    json: bool,
) -> Result<String, Fail> {
    let role = common
        .role
        .clone()
        .or_else(|| env.get("BACKLOT_ROLE").map(String::from))
        .unwrap_or_else(|| "user".to_string());
    if role != "user" {
        return Err(Fail::refused(format!(
            "role '{role}' cannot do this; the user can"
        )));
    }
    let base = crate::cli::base(env, common)?;
    let report = execute(&base, archived, new_name, dry_run)?;
    format_report(&report, json)
}

/// The copy itself on an explicit base — shared by the CLI and the
/// request queue.
pub(crate) fn execute(
    base: &Path,
    archived: &str,
    new_name: Option<&str>,
    dry_run: bool,
) -> Result<RestoreReport, Fail> {
    let src = find_archived(base, archived)?;
    // The studio id the restored ledger records under: the archive's
    // own `<id>` prefix, or the `--name` name.
    let (default_id, _) = split_archive(archived);
    let name = match new_name {
        Some(n) => crate::cli::check_studio_name(n)?,
        None => crate::cli::check_studio_name(&default_id)?,
    };
    let dest = store::studio_dir(base, &name);
    if dest.join("events.jsonl").is_file() || dest.exists() {
        return Err(Fail::refused(format!(
            "a studio named '{name}' already exists — pick another name with --name"
        )));
    }
    let report = RestoreReport {
        archived: archived.to_string(),
        name: name.clone(),
        dest: dest.to_string_lossy().into_owned(),
        dry_run,
        renamed: new_name.is_some(),
    };
    if dry_run {
        return Ok(report);
    }
    // Copy into a staging tree beside `studios/`, never inside it, so a
    // half-copied tree never lists as a studio; only a full copy is
    // renamed into `studios/<name>`. A failure removes the staging tree,
    // so the name stays free for a retry.
    let staged = staging_dir(base, &name);
    if let Err(e) = copy_tree(&src, &staged) {
        return Err(clean_staging(e, &staged));
    }
    if let Some(parent) = dest.parent()
        && let Err(e) = crate::fsutil::create_dir_all_synced(parent)
    {
        return Err(clean_staging(
            Fail::refused(format!("create studios directory: {e}")),
            &staged,
        ));
    }
    if let Err(e) = delete_ops::rename_noreplace(&staged, &dest) {
        return Err(clean_staging(e, &staged));
    }
    if let Err(e) = crate::fsutil::sync_parent_dir(&dest) {
        return Err(Fail::refused(format!("sync studios directory: {e}")));
    }
    Ok(report)
}

/// The staging tree a restore copies into — `<base>/staging/` beside
/// `studios/`, keyed by the destination name and unique per process run
/// so a crashed attempt's leftover never collides with a retry.
fn staging_dir(base: &Path, name: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    base.join("staging")
        .join(format!("{name}-{}-{stamp}", std::process::id()))
}

/// Drop a failed attempt's staging tree and report the failure — naming
/// where the tree stayed when even the cleanup failed.
fn clean_staging(e: Fail, staged: &Path) -> Fail {
    match std::fs::remove_dir_all(staged) {
        Ok(()) => e,
        Err(cleanup) => Fail::refused(format!(
            "{}; could not remove the staging tree {}: {cleanup}",
            e.message(),
            staged.display()
        )),
    }
}

/// The human line or the `--json` document.
pub(crate) fn format_report(r: &RestoreReport, json: bool) -> Result<String, Fail> {
    if json {
        return serde_json::to_string_pretty(r)
            .map_err(|e| Fail::refused(format!("studio restore: {e}")));
    }
    if r.dry_run {
        return Ok(format!(
            "dry run: would restore {} as finished studio '{}' at {} — nothing copied",
            r.archived, r.name, r.dest
        ));
    }
    Ok(format!(
        "restored {} as finished studio '{}' — reopen a person with 'backlot reopen --person <key>'",
        r.archived, r.name
    ))
}

/// The archive entry named `archived`, or one carrying that studio id
/// when a bare id is given and exactly one entry matches.
fn find_archived(base: &Path, archived: &str) -> Result<std::path::PathBuf, Fail> {
    let entries = store::archived_studios(base)
        .map_err(|e| Fail::refused(format!("cannot read the archive: {e}")))?;
    if let Some((_, dir)) = entries.iter().find(|(name, _)| name == archived) {
        return Ok(dir.clone());
    }
    let matches: Vec<&(String, std::path::PathBuf)> = entries
        .iter()
        .filter(|(name, _)| split_archive(name).0 == archived)
        .collect();
    match matches.as_slice() {
        [one] => Ok(one.1.clone()),
        [] => Err(Fail::refused(format!("no archived studio '{archived}'"))),
        _ => Err(Fail::refused(format!(
            "several archived studios carry the id '{archived}' — name one by its full archive entry"
        ))),
    }
}

/// The `(id, stamp)` an archive entry's name carries.
fn split_archive(name: &str) -> (String, String) {
    match name.rsplit_once('-') {
        Some((id, stamp)) => (id.to_string(), stamp.to_string()),
        None => (name.to_string(), String::new()),
    }
}

/// Copy a directory tree — `archive/<id>-<stamp>` into a staging tree —
/// with no symlink following. The ledger is the source of truth; `work/`
/// is not required for a finished studio and is copied only if it is
/// still there. Every entry is read with `entry?`: a skipped entry would
/// make a restored studio quietly incomplete. Symlinks and special files
/// are refused by name, never silently dropped.
fn copy_tree(src: &Path, dst: &Path) -> Result<(), Fail> {
    std::fs::create_dir_all(dst)
        .map_err(|e| Fail::refused(format!("cannot create {}: {e}", dst.display())))?;
    let entries = std::fs::read_dir(src)
        .map_err(|e| Fail::refused(format!("cannot read the archive: {e}")))?;
    for entry in entries {
        let entry = entry.map_err(|e| {
            Fail::refused(format!("cannot read an entry in {}: {e}", src.display()))
        })?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| Fail::refused(format!("cannot read {}: {e}", from.display())))?;
        if file_type.is_dir() {
            copy_tree(&from, &to)?;
        } else if file_type.is_file() {
            std::fs::copy(&from, &to)
                .map_err(|e| Fail::refused(format!("cannot copy {}: {e}", from.display())))?;
        } else if file_type.is_symlink() {
            return Err(Fail::refused(format!(
                "cannot restore {}: a symlink is not copied",
                from.display()
            )));
        } else {
            return Err(Fail::refused(format!(
                "cannot restore {}: not a regular file or directory",
                from.display()
            )));
        }
    }
    Ok(())
}
