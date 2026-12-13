//! `backlot studio migrate [<studio> | --all] [--dry-run]` (P4a):
//! rewrite a ledger's `events.jsonl` at the current schema version —
//! pre-versioning lines get their `v`, a torn tail is dropped —
//! under the same `events.lock` appends take. No event is appended.
//!
//! A real run first copies the log to `events.jsonl.v0.bak` (an
//! existing backup is kept, never overwritten), writes the migrated
//! lines to a temp file in the same directory, fsyncs and renames
//! over `events.jsonl`, then replays the rewritten log and refuses
//! to report success unless the state matches identically.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::cli::Fail;
use crate::store::{self, StoreError};

/// Keep one byte-identical pre-migration backup. An existing backup
/// is reused only when its bytes equal the current log; any other
/// content is refused instead of silently trusted.
fn ensure_backup(backup: &Path, original: &[u8], name: &str) -> Result<(), Fail> {
    match fs::read(backup) {
        Ok(existing) if existing == original => Ok(()),
        Ok(_) => Err(Fail::refused(format!(
            "{name}: backup {} differs from the current events.jsonl; move it aside and migrate again",
            backup.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            crate::fsutil::write_atomic(backup, original)
                .map_err(|e| Fail::refused(format!("{name}: backup {}: {e}", backup.display())))
        }
        Err(e) => Err(Fail::refused(format!(
            "{name}: backup {}: {e}",
            backup.display()
        ))),
    }
}

fn store_err(e: StoreError<()>) -> Fail {
    match e {
        StoreError::Io(e) => Fail::refused(e.to_string()),
        StoreError::Corrupt(c) => Fail::refused(c.to_string()),
        _ => Fail::refused("unexpected error"),
    }
}

/// A ledger directory to migrate: its label in output and which
/// replay/migration pair applies.
struct Target {
    name: String,
    dir: PathBuf,
    hollywood: bool,
}

pub(crate) fn run(
    base: &Path,
    named: Option<String>,
    all: bool,
    dry_run: bool,
) -> Result<String, Fail> {
    let mut targets = Vec::new();
    match (named, all) {
        (Some(name), false) => {
            let name = crate::cli::check_studio_name(&name)?;
            let dir = store::studio_dir(base, &name);
            if !dir.join("events.jsonl").is_file() {
                return Err(Fail::refused(format!("no studio '{name}'")));
            }
            targets.push(Target {
                name,
                dir,
                hollywood: false,
            });
        }
        (None, true) => {
            for name in store::studios(base).map_err(|e| Fail::refused(e.to_string()))? {
                let dir = store::studio_dir(base, &name);
                if dir.join("events.jsonl").is_file() {
                    targets.push(Target {
                        name,
                        dir,
                        hollywood: false,
                    });
                }
            }
            let hdir = store::hollywood_dir(base);
            if hdir.join("events.jsonl").is_file() {
                targets.push(Target {
                    name: "hollywood".into(),
                    dir: hdir,
                    hollywood: true,
                });
            }
            if targets.is_empty() {
                return Err(Fail::refused("no ledgers to migrate"));
            }
        }
        _ => return Err(Fail::usage("give a studio or --all, not both")),
    }
    let mut out = String::new();
    for t in &targets {
        let _ = writeln!(out, "{}", migrate_log(t, dry_run)?);
    }
    Ok(out)
}

/// The replayed state used for the pre/post-write equality check —
/// one per ledger type, since the two states are different types.
enum Image {
    Studio(Box<backlot_model::StudioState>),
    Hollywood(Box<backlot_model::hollywood::HollywoodState>),
}

fn image(dir: &Path, hollywood: bool) -> Result<Image, Fail> {
    if hollywood {
        Ok(Image::Hollywood(Box::new(
            store::load_hstate(dir).map_err(store_err)?,
        )))
    } else {
        Ok(Image::Studio(Box::new(
            store::load_state(dir).map_err(store_err)?,
        )))
    }
}

/// Migrate one ledger's `events.jsonl`, returning the report line.
fn migrate_log(t: &Target, dry_run: bool) -> Result<String, Fail> {
    let migrate: store::MigrateFn = if t.hollywood {
        backlot_model::migrate::migrate_hollywood_value
    } else {
        backlot_model::migrate::migrate_event_value
    };
    let _lock = store::take_lock(&t.dir).map_err(|e| Fail::refused(e.to_string()))?;
    let path = t.dir.join("events.jsonl");
    let bytes = fs::read(&path).map_err(|e| Fail::refused(format!("{}: {e}", t.name)))?;

    // Split lines exactly as `store::parse_log` does: empty lines
    // skip, a last line without its newline is a torn tail. Parse the
    // raw bytes so a non-UTF-8 line refuses instead of being rewritten
    // as lossy text, and keep unchanged lines byte-identical.
    let terminated = bytes.ends_with(b"\n");
    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut total = 0usize;
    let mut changed = 0usize;
    let mut torn = false;
    let mut it = bytes.split(|b| *b == b'\n').enumerate().peekable();
    while let Some((i, line)) = it.next() {
        if line.is_empty() {
            continue;
        }
        if it.peek().is_none() && !terminated {
            torn = true;
            continue;
        }
        total += 1;
        let val: serde_json::Value = serde_json::from_slice(line)
            .map_err(|e| Fail::refused(format!("{}: events.jsonl line {}: {e}", t.name, i + 1)))?;
        let (val, ch) = migrate(val)
            .map_err(|e| Fail::refused(format!("{}: events.jsonl line {}: {e}", t.name, i + 1)))?;
        if ch {
            changed += 1;
            lines.push(serde_json::to_vec(&val).map_err(|e| Fail::refused(e.to_string()))?);
        } else {
            lines.push(line.to_vec());
        }
    }

    let ver = backlot_model::event::LEDGER_VERSION;
    if changed == 0 && !torn {
        return Ok(format!(
            "{}: already at ledger v{} ({} events)",
            t.name, ver, total
        ));
    }
    if dry_run {
        let tail = if torn { "; a torn tail would drop" } else { "" };
        return Ok(format!(
            "{}: would migrate {}/{} events to ledger v{}{}",
            t.name, changed, total, ver, tail
        ));
    }

    // The before-image the post-write replay must equal.
    let before = image(&t.dir, t.hollywood)?;

    let backup = t.dir.join("events.jsonl.v0.bak");
    ensure_backup(&backup, &bytes, &t.name)?;
    let mut body = Vec::new();
    for line in &lines {
        body.extend_from_slice(line);
        body.push(b'\n');
    }
    crate::fsutil::write_atomic(&path, &body)
        .map_err(|e| Fail::refused(format!("{}: rewrite events.jsonl: {e}", t.name)))?;

    let same = match (&before, t.hollywood) {
        (Image::Studio(b), false) => store::load_state(&t.dir).map_err(store_err)? == **b,
        (Image::Hollywood(b), true) => store::load_hstate(&t.dir).map_err(store_err)? == **b,
        _ => return Err(Fail::refused(format!("{}: internal mismatch", t.name))),
    };
    if !same {
        return Err(Fail::refused(format!(
            "{}: replay differs after migration; original kept in {}",
            t.name,
            backup.display()
        )));
    }
    let tail = if torn { "; dropped a torn tail" } else { "" };
    Ok(format!(
        "{}: migrated {}/{} events to ledger v{}{}",
        t.name, changed, total, ver, tail
    ))
}
