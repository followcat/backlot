//! The studio state directory and the append-only event log.
//!
//! Layout (ledger.md): `<base>/studios/<studio>/events.jsonl` plus
//! `events.lock` for the flock, and `req/`, `plan/`, `reports/`,
//! `messages/` holding copies of file content. Appends run under the
//! lock: assign the next `seq`, write one line, fsync. A torn last
//! line from a killed process is ignored on read and truncated before
//! the next append.

use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::AsRawFd;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use backlot_model::NewEvent;
use backlot_model::event::Event;
use backlot_model::hollywood::{self, HRefusal, HollywoodEvent, HollywoodState, NewHollywoodEvent};
use backlot_model::state::{StudioState, replay};
use backlot_model::validate::{Refusal, validate};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// A file a command wants copied into the studio directory; `dest` is
/// relative to the studio dir so the ledger never points elsewhere.
/// `append` is the stage's own annotation — bytes the source file
/// never carried, written after the copy lands.
pub struct PendingFile {
    pub src: PathBuf,
    pub dest: String,
    pub append: Option<String>,
}

/// What an append builds inside the lock: the event and its file copies.
pub struct Pending {
    pub event: NewEvent,
    pub files: Vec<PendingFile>,
}

/// The same for Hollywood's ledger.
pub struct HPending {
    pub event: NewHollywoodEvent,
    pub files: Vec<PendingFile>,
}

/// The last log line was not newline-terminated or could not be parsed;
/// middle lines are never tolerated.
#[derive(Debug)]
pub struct Corrupt {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for Corrupt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "events.jsonl line {}: {}", self.line, self.message)
    }
}

/// Append/read failures. `Build` carries the command's own error
/// type, `Refused` the model's (`Refusal` for studios, `HRefusal`
/// for Hollywood).
#[derive(Debug)]
pub enum StoreError<E, V = Refusal> {
    Io(io::Error),
    Corrupt(Corrupt),
    Refused(V),
    Build(E),
}

impl<E, V> From<io::Error> for StoreError<E, V> {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl<E> From<Refusal> for StoreError<E> {
    fn from(e: Refusal) -> Self {
        StoreError::Refused(e)
    }
}

impl<E> From<HRefusal> for StoreError<E, HRefusal> {
    fn from(e: HRefusal) -> Self {
        StoreError::Refused(e)
    }
}

/// A nonempty environment value. An empty variable acts as unset for
/// every state and config root, so no empty `XDG_STATE_HOME`, `HOME`
/// or `BACKLOT_STATE_DIR` can collapse into a path beside the cwd.
pub(crate) fn env_nonempty<'a>(env: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    env.get(key).map(String::as_str).filter(|v| !v.is_empty())
}

/// The parent every core's state lives under:
/// `$XDG_STATE_HOME/backlot` or `~/.local/state/backlot`.
pub fn root_dir(env: &BTreeMap<String, String>) -> PathBuf {
    if let Some(x) = env_nonempty(env, "XDG_STATE_HOME") {
        return PathBuf::from(x).join("backlot");
    }
    // A missing or empty HOME falls back to `/`, keeping the path
    // absolute; a relative fallback would put state in the cwd.
    let home = PathBuf::from(env_nonempty(env, "HOME").unwrap_or("/"));
    home.join(".local/state/backlot")
}

/// The per-core base directory: `$BACKLOT_STATE_DIR` always wins;
/// otherwise `root_dir/<core id>` so scratch sessions stay apart.
pub fn base_dir(env: &BTreeMap<String, String>, core_id: &str) -> PathBuf {
    if let Some(d) = env_nonempty(env, "BACKLOT_STATE_DIR") {
        return PathBuf::from(d);
    }
    root_dir(env).join(sanitize(core_id))
}

/// `studios/<name>` under the base directory.
pub fn studio_dir(base: &Path, name: &str) -> PathBuf {
    base.join("studios").join(name)
}

/// `<base>/archive` holding archived studio directories (`<id>-<stamp>`).
pub fn archive_dir(base: &Path) -> PathBuf {
    base.join("archive")
}

/// Archived studio directories under `<base>/archive/`, sorted by
/// directory name.
pub fn archived_studios(base: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let dir = archive_dir(base);
    match fs::read_dir(&dir) {
        Ok(entries) => {
            for e in entries {
                let e = e?;
                let path = e.path();
                if e.file_type()?.is_dir() && path.join("events.jsonl").exists() {
                    out.push((e.file_name().to_string_lossy().into_owned(), path));
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Hollywood's own ledger directory, `<base>/hollywood/` — beside
/// `studios/`, never inside it, so `studios()` and every studio rule
/// pass over it (D13).
pub fn hollywood_dir(base: &Path) -> PathBuf {
    base.join("hollywood")
}

/// All known studio names under the base directory.
pub fn studios(base: &Path) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    let dir = base.join("studios");
    match fs::read_dir(&dir) {
        Ok(entries) => {
            for e in entries {
                let e = e?;
                if e.file_type()?.is_dir() && e.path().join("events.jsonl").exists() {
                    out.push(e.file_name().to_string_lossy().into_owned());
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    out.sort();
    Ok(out)
}

/// All known studio names under the base directory, tolerating bad
/// entries: one entry that cannot be read — its `read_dir` item, or its
/// `file_type()` as a concurrent delete gives — is skipped and its
/// reason returned for the caller to log once, so no single bad entry
/// can end a daemon tick. A missing `studios/` directory is an empty
/// list; a directory that cannot be opened still fails, which the CLI's
/// strict [`studios`] surfaces on demand.
pub(crate) fn studios_tolerant(base: &Path) -> io::Result<(Vec<String>, Vec<String>)> {
    let dir = base.join("studios");
    match fs::read_dir(&dir) {
        Ok(entries) => Ok(tolerant_names(entries, &dir, fs::DirEntry::file_type)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((Vec::new(), Vec::new())),
        Err(e) => Err(e),
    }
}

/// [`studios_tolerant`] over an arbitrary entry source: `file_type` is
/// the seam a test uses to fail one entry deterministically. Names come
/// back sorted; every bad entry comes back as a reason naming its path.
pub(crate) fn tolerant_names<I, F>(
    entries: I,
    dir: &Path,
    mut file_type: F,
) -> (Vec<String>, Vec<String>)
where
    I: IntoIterator<Item = io::Result<fs::DirEntry>>,
    F: FnMut(&fs::DirEntry) -> io::Result<fs::FileType>,
{
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errors.push(format!("cannot read an entry in {}: {e}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        match file_type(&entry) {
            Ok(t) if t.is_dir() && path.join("events.jsonl").exists() => {
                out.push(entry.file_name().to_string_lossy().into_owned());
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("cannot read {}: {e}", path.display())),
        }
    }
    out.sort();
    (out, errors)
}

/// A sane file/dir name component: keep a small charset.
pub fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with('.') {
        format!("x{s}")
    } else {
        s
    }
}

/// The migration a log type needs — studio lines and Hollywood's own
/// each name theirs (`backlot_model::migrate`).
pub type MigrateFn = fn(
    serde_json::Value,
) -> Result<(serde_json::Value, bool), backlot_model::migrate::MigrateError>;

/// Parse newline-terminated log lines, returning the events, whether
/// an unterminated tail was ignored and the byte offset that tail
/// starts at. Middle lines are never tolerated, and a line holding a
/// non-UTF-8 byte is corrupt rather than silently read as lossy text.
fn parse_log_parts<T: DeserializeOwned>(
    bytes: &[u8],
    migrate: MigrateFn,
) -> Result<(Vec<T>, bool, usize), Corrupt> {
    let mut events = Vec::new();
    let mut pos = 0usize;
    let mut line_no = 0usize;
    while pos < bytes.len() {
        let Some(rel_nl) = bytes[pos..].iter().position(|b| *b == b'\n') else {
            break;
        };
        let end = pos + rel_nl;
        line_no += 1;
        let raw = &bytes[pos..end];
        pos = end + 1;
        if raw.is_empty() {
            continue;
        }
        let corrupt = |e: &dyn std::fmt::Display| Corrupt {
            line: line_no,
            message: e.to_string(),
        };
        let val = match serde_json::from_slice::<serde_json::Value>(raw) {
            Ok(v) => v,
            Err(err) => return Err(corrupt(&err)),
        };
        let (val, _) = migrate(val).map_err(|e| corrupt(&e))?;
        match serde_json::from_value::<T>(val) {
            Ok(e) => events.push(e),
            Err(err) => return Err(corrupt(&err)),
        }
    }
    Ok((events, pos < bytes.len(), pos))
}

/// Parse log bytes — the event type is the caller's: `Event` for a
/// studio ledger, `HollywoodEvent` for Hollywood's. Every line's
/// JSON value passes through `migrate` before it deserializes, so a
/// pre-versioning line (no `v`) loads transparently and a line
/// stamped by a newer backlot fails with the upgrade message instead
/// of an opaque serde error. Returns the events and whether a torn
/// tail was ignored. A newline-terminated line that does not parse
/// or migrate is corrupt.
pub fn parse_log<T: DeserializeOwned>(
    bytes: &[u8],
    migrate: MigrateFn,
) -> Result<(Vec<T>, bool), Corrupt> {
    parse_log_parts(bytes, migrate).map(|(events, torn, _)| (events, torn))
}

/// Read `events.jsonl`; a missing file reads as an empty log.
fn load<T: DeserializeOwned>(
    dir: &Path,
    migrate: MigrateFn,
    site: &Location<'_>,
) -> Result<(Vec<T>, bool), StoreError<()>> {
    let started = std::time::Instant::now();
    let path = dir.join("events.jsonl");
    match fs::read(&path) {
        Ok(bytes) => {
            let parsed = parse_log(&bytes, migrate);
            let events = parsed.as_ref().map(|(events, _)| events.len()).unwrap_or(0);
            ledger_perf_record(site, false, false, 1, bytes.len(), events, 0, started);
            parsed.map_err(StoreError::Corrupt)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            ledger_perf_record(site, false, false, 0, 0, 0, 0, started);
            Ok((Vec::new(), false))
        }
        Err(e) => Err(StoreError::Io(e)),
    }
}

/// Read a studio's `events.jsonl`.
#[track_caller]
pub fn load_events(dir: &Path) -> Result<(Vec<Event>, bool), StoreError<()>> {
    load(
        dir,
        backlot_model::migrate::migrate_event_value,
        Location::caller(),
    )
}

/// Read Hollywood's `events.jsonl`.
#[track_caller]
pub fn load_hevents(dir: &Path) -> Result<(Vec<HollywoodEvent>, bool), StoreError<()>> {
    load(
        dir,
        backlot_model::migrate::migrate_hollywood_value,
        Location::caller(),
    )
}

/// The identity, length, mtime and trailing-byte fingerprint a cached
/// reduced state covers. The tail fingerprint makes an in-place rewrite
/// visible even when it preserves length, inode and (on a coarse enough
/// filesystem) mtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LedgerMark {
    dev: u64,
    ino: u64,
    len: u64,
    mtime_ns: i64,
    ctime_ns: i64,
    tail_len: u64,
    tail_hash: u64,
}

struct LedgerCacheEntry {
    type_id: TypeId,
    mark: LedgerMark,
    next_seq: u64,
    state: Box<dyn Any + Send>,
}

static LEDGER_CACHE_ENABLED: AtomicBool = AtomicBool::new(true);

#[cfg(test)]
pub(crate) fn ledger_cache_set_enabled(enabled: bool) {
    LEDGER_CACHE_ENABLED.store(enabled, Ordering::Relaxed);
}

fn ledger_cache_enabled() -> bool {
    LEDGER_CACHE_ENABLED.load(Ordering::Relaxed)
}

fn ledger_cache() -> &'static Mutex<BTreeMap<PathBuf, LedgerCacheEntry>> {
    static CACHE: OnceLock<Mutex<BTreeMap<PathBuf, LedgerCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

const LEDGER_TAIL_PRINT_LEN: u64 = 256;

fn ledger_tail_hash(bytes: &[u8]) -> u64 {
    // FNV-1a, with the tail length mixed in: cheap and stable, and used
    // only as a rewrite detector beside inode, length and mtime.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^ (bytes.len() as u64).wrapping_mul(0x9e3779b97f4a7c15)
}

fn ledger_tail_at(path: &Path, end: u64) -> io::Result<(u64, u64)> {
    if end == 0 {
        return Ok((0, ledger_tail_hash(&[])));
    }
    let tail_len = end.min(LEDGER_TAIL_PRINT_LEN);
    let mut file = File::open(path)?;
    file.seek(io::SeekFrom::Start(end - tail_len))?;
    let mut bytes = vec![0; tail_len as usize];
    file.read_exact(&mut bytes)?;
    Ok((tail_len, ledger_tail_hash(&bytes)))
}

fn ledger_mark_at(dir: &Path, end: u64) -> io::Result<Option<(LedgerMark, u64)>> {
    let path = dir.join("events.jsonl");
    match fs::metadata(&path) {
        Ok(meta) => {
            let file_len = meta.len();
            if end > file_len {
                return Ok(None);
            }
            let (tail_len, tail_hash) = ledger_tail_at(&path, end)?;
            Ok(Some((
                LedgerMark {
                    dev: meta.dev(),
                    ino: meta.ino(),
                    len: end,
                    mtime_ns: meta.mtime().max(0) * 1_000_000_000 + meta.mtime_nsec().max(0),
                    ctime_ns: meta.ctime().max(0) * 1_000_000_000 + meta.ctime_nsec().max(0),
                    tail_len,
                    tail_hash,
                },
                file_len,
            )))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn ledger_mark(dir: &Path) -> io::Result<Option<LedgerMark>> {
    match fs::metadata(dir.join("events.jsonl")) {
        Ok(meta) => Ok(Some(LedgerMark {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime_ns: meta.mtime().max(0) * 1_000_000_000 + meta.mtime_nsec().max(0),
            ctime_ns: meta.ctime().max(0) * 1_000_000_000 + meta.ctime_nsec().max(0),
            tail_len: 0,
            tail_hash: ledger_tail_hash(&[]),
        })),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn cached_reduced<S>(dir: &Path) -> Option<(S, LedgerMark, u64)>
where
    S: Clone + Send + 'static,
{
    let cache = ledger_cache().lock().ok()?;
    let entry = cache.get(dir)?;
    if entry.type_id != TypeId::of::<S>() {
        return None;
    }
    let state = entry.state.downcast_ref::<S>()?.clone();
    Some((state, entry.mark, entry.next_seq))
}

fn cache_reduced<S>(dir: &Path, state: &S, mark: LedgerMark, next_seq: u64)
where
    S: Clone + Send + 'static,
{
    if !ledger_cache_enabled() {
        return;
    }
    if let Ok(mut cache) = ledger_cache().lock() {
        cache.insert(
            dir.to_path_buf(),
            LedgerCacheEntry {
                type_id: TypeId::of::<S>(),
                mark,
                next_seq,
                state: Box::new(state.clone()),
            },
        );
    }
}

fn read_from(path: &Path, offset: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(io::SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Per-thread ledger-read measurements, keyed by the caller's source
/// location. Tests reset them before a measurement; production keeps the
/// tiny bookkeeping cost even when nobody reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LedgerReadStats {
    pub loads: u64,
    pub cache_hits: u64,
    pub incremental_loads: u64,
    pub full_loads: u64,
    pub opens: u64,
    pub bytes_read: u64,
    pub events_parsed: u64,
    pub events_reduced: u64,
    pub tail_scan_bytes: u64,
    pub nanos: u64,
}

pub(crate) type LedgerPerfSnapshot = BTreeMap<String, LedgerReadStats>;

thread_local! {
    static LEDGER_PERF: std::cell::RefCell<LedgerPerfSnapshot> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

#[cfg(test)]
pub(crate) fn ledger_perf_reset() {
    LEDGER_PERF.with(|perf| perf.borrow_mut().clear());
}

#[cfg(test)]
pub(crate) fn ledger_perf_snapshot() -> LedgerPerfSnapshot {
    LEDGER_PERF.with(|perf| perf.borrow().clone())
}

#[allow(clippy::too_many_arguments)]
fn ledger_perf_record(
    site: &Location<'_>,
    hit: bool,
    incremental: bool,
    opens: u64,
    bytes: usize,
    parsed: usize,
    reduced: usize,
    started: std::time::Instant,
) {
    LEDGER_PERF.with(|perf| {
        let mut perf = perf.borrow_mut();
        let stats = perf
            .entry(format!("{}:{}", site.file(), site.line()))
            .or_default();
        stats.loads += 1;
        stats.cache_hits += u64::from(hit);
        stats.incremental_loads += u64::from(incremental);
        stats.full_loads += u64::from(!hit && !incremental);
        stats.opens += opens;
        stats.bytes_read += bytes as u64;
        stats.events_parsed += parsed as u64;
        stats.events_reduced += reduced as u64;
        stats.nanos += started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    });
}

fn ledger_perf_tail_scan(site: &Location<'_>, bytes: usize) {
    LEDGER_PERF.with(|perf| {
        let mut perf = perf.borrow_mut();
        let stats = perf
            .entry(format!("{}:{}", site.file(), site.line()))
            .or_default();
        stats.tail_scan_bytes += bytes as u64;
    });
}

const APPEND_TAIL_SCAN_CHUNK: u64 = 64 * 1024;

/// The length of the complete-line prefix and the bytes inspected to
/// prove it. Normal ledger lines are far below one chunk; a pathological
/// line longer than the chunk walks backwards so truncation keeps its
/// old exact semantics.
fn complete_prefix_len(path: &Path) -> io::Result<(u64, usize)> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(e),
    };
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok((0, 0));
    }
    let mut end = len;
    let mut scanned = 0usize;
    loop {
        let start = end.saturating_sub(APPEND_TAIL_SCAN_CHUNK);
        let take = (end - start) as usize;
        file.seek(io::SeekFrom::Start(start))?;
        let mut bytes = vec![0; take];
        file.read_exact(&mut bytes)?;
        scanned += take;
        if bytes.ends_with(b"\n") {
            return Ok((len, scanned));
        }
        if let Some(pos) = bytes.iter().rposition(|b| *b == b'\n') {
            return Ok((start + pos as u64 + 1, scanned));
        }
        if start == 0 {
            return Ok((0, scanned));
        }
        end = start;
    }
}

/// Load a ledger's reduced state through the process-local append-only
/// cache. A hit keyed by the same device/inode and byte length clones no
/// events and parses nothing; growth folds only the complete lines after
/// the cached offset. Shrinks, replacement files and first reads fall
/// back to a full parse. An unterminated tail is never part of the mark,
/// so the append lock's truncation of it forces the correct reload.
fn load_reduced<Ev, S, R, A>(
    dir: &Path,
    migrate: MigrateFn,
    reduce: R,
    mut apply: A,
    site: &Location<'_>,
) -> Result<(S, LedgerMark, u64), StoreError<()>>
where
    Ev: DeserializeOwned + HasSeq,
    S: Clone + Send + 'static,
    R: Fn(&[Ev]) -> S,
    A: FnMut(&mut S, &Ev),
{
    let started = std::time::Instant::now();
    let path = dir.join("events.jsonl");
    let current = ledger_mark(dir)?;
    let Some(current) = current else {
        let state = reduce(&[]);
        let mark = LedgerMark {
            dev: 0,
            ino: 0,
            len: 0,
            mtime_ns: 0,
            ctime_ns: 0,
            tail_len: 0,
            tail_hash: ledger_tail_hash(&[]),
        };
        cache_reduced(dir, &state, mark, 1);
        return Ok((state, mark, 1));
    };
    if ledger_cache_enabled()
        && let Some((mut state, mark, mut next_seq)) = cached_reduced::<S>(dir)
        && mark.dev == current.dev
        && mark.ino == current.ino
    {
        if mark.len == current.len
            && mark.mtime_ns == current.mtime_ns
            && mark.ctime_ns == current.ctime_ns
        {
            ledger_perf_record(site, true, false, 0, 0, 0, 0, started);
            return Ok((state, mark, next_seq));
        }
        if mark.len < current.len {
            let boundary = ledger_tail_at(&path, mark.len)?;
            // Growth is append-like only while the cached prefix is
            // still there. An in-place rewrite that grows the file
            // falls through to a full parse instead of treating the
            // length delta as appended JSON lines.
            if boundary == (mark.tail_len, mark.tail_hash) {
                let bytes = read_from(&path, mark.len)?;
                let (events, _, consumed) =
                    parse_log_parts::<Ev>(&bytes, migrate).map_err(StoreError::Corrupt)?;
                for event in &events {
                    next_seq = next_seq.max(event.seq() + 1);
                    apply(&mut state, event);
                }
                let mut grown = LedgerMark {
                    len: mark.len + consumed as u64,
                    ..mark
                };
                if let Some((fresh, file_len)) = ledger_mark_at(dir, grown.len)? {
                    // The reduced state covers `grown.len`; the fingerprint
                    // must describe exactly that prefix. For a newline-terminated
                    // append the file is that prefix; a torn suffix is not part
                    // of the mark, so keep the old conservative fingerprint then.
                    if file_len == grown.len {
                        grown = fresh;
                    }
                }
                cache_reduced(dir, &state, grown, next_seq);
                ledger_perf_record(
                    site,
                    false,
                    true,
                    u64::from(mark.len > 0) + 1 + u64::from(grown.len > 0),
                    bytes.len(),
                    events.len(),
                    events.len(),
                    started,
                );
                return Ok((state, grown, next_seq));
            }
        }
    }

    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(StoreError::Io(e)),
    };
    let (events, _, consumed) =
        parse_log_parts::<Ev>(&bytes, migrate).map_err(StoreError::Corrupt)?;
    let next_seq = events.iter().map(|e| e.seq()).max().unwrap_or(0) + 1;
    let state = reduce(&events);
    let mark = ledger_mark_at(dir, consumed as u64)?
        .map(|(m, _)| m)
        .unwrap_or(LedgerMark {
            len: consumed as u64,
            ..current
        });
    cache_reduced(dir, &state, mark, next_seq);
    ledger_perf_record(
        site,
        false,
        false,
        u64::from(!bytes.is_empty()) + u64::from(consumed > 0),
        bytes.len(),
        events.len(),
        events.len(),
        started,
    );
    Ok((state, mark, next_seq))
}

/// Replay a studio directory into its state.
#[track_caller]
pub fn load_state(dir: &Path) -> Result<StudioState, StoreError<()>> {
    Ok(load_reduced::<Event, StudioState, _, _>(
        dir,
        backlot_model::migrate::migrate_event_value,
        replay,
        backlot_model::state::apply,
        Location::caller(),
    )?
    .0)
}

/// Replay Hollywood's directory into its state.
#[track_caller]
pub fn load_hstate(dir: &Path) -> Result<HollywoodState, StoreError<()>> {
    Ok(load_reduced::<HollywoodEvent, HollywoodState, _, _>(
        dir,
        backlot_model::migrate::migrate_hollywood_value,
        hollywood::replay,
        hollywood::apply,
        Location::caller(),
    )?
    .0)
}

pub(crate) struct LockGuard(File);

/// Take the append lock on `events.lock` (created if missing).
pub(crate) fn take_lock(dir: &Path) -> io::Result<LockGuard> {
    let f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("events.lock"))?;
    #[cfg(unix)]
    loop {
        let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) };
        if rc == 0 {
            break;
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
    #[cfg(not(unix))]
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "flock requires unix",
        ));
    }
    Ok(LockGuard(f))
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

/// The `seq` accessor `append_locked` needs over both event types.
trait HasSeq {
    fn seq(&self) -> u64;
}

impl HasSeq for Event {
    fn seq(&self) -> u64 {
        self.seq
    }
}

impl HasSeq for HollywoodEvent {
    fn seq(&self) -> u64 {
        self.seq
    }
}

/// Append one or more events under the lock. `build` sees the replayed
/// state and the first seq it will get; it may stage file copies per
/// event. Order: truncate a torn tail, build, validate every event
/// against the state its predecessors leave, copy files, write + fsync.
/// A later event's `dest` names must use the seq it is stamped with.
/// `reduce`, `stamp` and `check` are the ledger's replay, stamping
/// and append-time rules — the shared core under `append` (studios)
/// and `append_hollywood`.
trait AppendGuard<V> {
    fn guard_state(&self) -> Result<(), V>;
}

impl AppendGuard<backlot_model::Refusal> for StudioState {
    fn guard_state(&self) -> Result<(), backlot_model::Refusal> {
        if self.unknown_kinds.is_empty() {
            Ok(())
        } else {
            Err(backlot_model::Refusal::NewerRecords(
                self.unknown_kinds.iter().cloned().collect(),
            ))
        }
    }
}

impl AppendGuard<backlot_model::hollywood::HRefusal> for backlot_model::hollywood::HollywoodState {
    fn guard_state(&self) -> Result<(), backlot_model::hollywood::HRefusal> {
        Ok(())
    }
}

struct AppendOps<R, St, C, A, Pre, W, Post> {
    reduce: R,
    stamp: St,
    check: C,
    apply: A,
    pre_copy: Pre,
    write_log: W,
    post_copy: Post,
    migrate: MigrateFn,
}

pub(crate) fn write_events_file(events_path: &Path, buf: &[u8]) -> io::Result<()> {
    let existed = events_path.is_file();
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(events_path)?;
    f.write_all(buf)?;
    f.sync_data()?;
    if !existed {
        crate::fsutil::sync_parent_dir(events_path)?;
    }
    Ok(())
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[track_caller]
fn append_locked<Ev, New, S, E, V, R, St, C, A, Pre, W, Post>(
    dir: &Path,
    now_override: Option<u64>,
    build: impl FnOnce(&S, u64, u64) -> Result<Vec<(New, Vec<PendingFile>)>, E>,
    mut ops: AppendOps<R, St, C, A, Pre, W, Post>,
) -> Result<Vec<Ev>, StoreError<E, V>>
where
    Ev: DeserializeOwned + Serialize + HasSeq,
    S: AppendGuard<V> + Clone + Send + 'static,
    R: Fn(&[Ev]) -> S,
    St: Fn(New, u64, u64) -> Ev,
    C: FnMut(&S, &New) -> Result<(), V>,
    A: FnMut(&mut S, &Ev),
    Pre: FnOnce(&[Ev], &[PendingFile]) -> Result<(), StoreError<E, V>>,
    W: FnOnce(&Path, &[u8]) -> io::Result<()>,
    Post: FnOnce(&S, &[Ev]),
{
    crate::fsutil::create_dir_all_synced(dir)?;
    let _lock = take_lock(dir)?;
    let events_path = dir.join("events.jsonl");
    // Truncate a torn tail before anything else uses the log, inspecting
    // only the tail window in the ordinary case rather than the whole log.
    let scan_site = Location::caller();
    let (keep, scanned) = complete_prefix_len(&events_path)?;
    ledger_perf_tail_scan(scan_site, scanned);
    let len = fs::metadata(&events_path).map(|m| m.len()).unwrap_or(0);
    if keep < len {
        OpenOptions::new()
            .write(true)
            .open(&events_path)?
            .set_len(keep)?;
    }
    let (mut state, mark, next_seq) = load_reduced::<Ev, S, _, _>(
        dir,
        ops.migrate,
        ops.reduce,
        |state, event| {
            (ops.apply)(state, event);
        },
        Location::caller(),
    )
    .map_err(|e| match e {
        StoreError::Io(e) => StoreError::Io(e),
        StoreError::Corrupt(e) => StoreError::Corrupt(e),
        StoreError::Refused(_) | StoreError::Build(_) => {
            unreachable!("ledger loads do not build or refuse")
        }
    })?;
    state.guard_state().map_err(StoreError::Refused)?;
    let now = now_override.unwrap_or_else(now_ms);
    let built = build(&state, next_seq, now).map_err(StoreError::Build)?;

    // Validate and stamp in order; each event sees the state the ones
    // before it leave, so a proposal and its supersede can be checked
    // together. Files copy after everything is valid.
    let mut stamped = Vec::with_capacity(built.len());
    let mut copies: Vec<PendingFile> = Vec::new();
    for (offset, (new, files)) in built.into_iter().enumerate() {
        let seq = next_seq + offset as u64;
        (ops.check)(&state, &new).map_err(StoreError::Refused)?;
        let event = (ops.stamp)(new, seq, now);
        (ops.apply)(&mut state, &event);
        stamped.push(event);
        copies.extend(files);
    }

    (ops.pre_copy)(&stamped, &copies)?;
    for pf in &copies {
        let dest = dir.join(&pf.dest);
        crate::design_doc::copy_pending_atomic(pf, &dest)?;
    }

    // One buffer, one `write_all`: a torn append can land a prefix of
    // the batch but never interleave or reorder within it, and a single
    // write before the fsync is the cheapest durable shape.
    let mut buf = Vec::new();
    for event in &stamped {
        serde_json::to_writer(&mut buf, event)
            .map_err(|e| StoreError::Io(io::Error::new(io::ErrorKind::InvalidData, e)))?;
        buf.push(b'\n');
    }
    (ops.write_log)(&events_path, &buf)?;
    let committed_len = mark.len + buf.len() as u64;
    let identity = ledger_mark_at(dir, committed_len)?
        .map(|(m, _)| m)
        .unwrap_or(mark);
    let committed = LedgerMark {
        len: committed_len,
        ..identity
    };
    cache_reduced(dir, &state, committed, next_seq + stamped.len() as u64);
    (ops.post_copy)(&state, &stamped);
    Ok(stamped)
}

/// One studio event into `dir`'s `events.jsonl`.
#[track_caller]
pub fn append<E, F>(dir: &Path, build: F) -> Result<Event, StoreError<E>>
where
    F: FnOnce(&StudioState, u64) -> Result<Pending, E>,
{
    let mut events = append_many(dir, move |state, seq| build(state, seq).map(|p| vec![p]))?;
    Ok(events.remove(0))
}

/// Like [`append`], passing the resolved append timestamp (`now_ms`) to
/// `build` (or using `now_override` in deterministic tests).
#[track_caller]
pub fn append_at<E, F>(
    dir: &Path,
    now_override: Option<u64>,
    build: F,
) -> Result<Event, StoreError<E>>
where
    F: FnOnce(&StudioState, u64, u64) -> Result<Pending, E>,
{
    let mut events = append_locked(
        dir,
        now_override,
        |state, seq, now| build(state, seq, now).map(|p| vec![(p.event, p.files)]),
        AppendOps {
            reduce: replay,
            stamp: |new: NewEvent, seq, ts| new.stamp(seq, ts),
            check: validate,
            apply: backlot_model::state::apply,
            pre_copy: |stamped: &[Event], copies: &[PendingFile]| {
                crate::design_doc::verify_pending_entries(stamped, copies)
            },
            write_log: write_events_file,
            post_copy: |state: &StudioState, stamped: &[Event]| {
                crate::design_doc::sync_on_append(dir, state, stamped);
                crate::decision_doc::sync_on_append(dir, state, stamped);
            },
            migrate: backlot_model::migrate::migrate_event_value,
        },
    )?;
    Ok(events.remove(0))
}

/// Several studio events into `dir`'s `events.jsonl` under one lock —
/// e.g. `message.queued` paired atomically with `design.entry`.
#[track_caller]
pub fn append_many<E, F>(dir: &Path, build: F) -> Result<Vec<Event>, StoreError<E>>
where
    F: FnOnce(&StudioState, u64) -> Result<Vec<Pending>, E>,
{
    append_locked(
        dir,
        None,
        |state, seq, _| {
            build(state, seq).map(|v| {
                v.into_iter()
                    .map(|p| (p.event, p.files))
                    .collect::<Vec<_>>()
            })
        },
        AppendOps {
            reduce: replay,
            stamp: |new: NewEvent, seq, ts| new.stamp(seq, ts),
            check: validate,
            apply: backlot_model::state::apply,
            pre_copy: |stamped: &[Event], copies: &[PendingFile]| {
                crate::design_doc::verify_pending_entries(stamped, copies)
            },
            write_log: write_events_file,
            post_copy: |state: &StudioState, stamped: &[Event]| {
                crate::design_doc::sync_on_append(dir, state, stamped);
                crate::decision_doc::sync_on_append(dir, state, stamped);
            },
            migrate: backlot_model::migrate::migrate_event_value,
        },
    )
}

#[cfg(test)]
pub(crate) fn append_with_test_hooks<E, F, W, Post>(
    dir: &Path,
    build: F,
    write_log: W,
    post_copy: Post,
) -> Result<Event, StoreError<E>>
where
    F: FnOnce(&StudioState, u64) -> Result<Pending, E>,
    W: FnOnce(&Path, &[u8]) -> io::Result<()>,
    Post: FnOnce(&StudioState, &[Event]),
{
    let mut events = append_locked(
        dir,
        None,
        |state, seq, _| build(state, seq).map(|p| vec![(p.event, p.files)]),
        AppendOps {
            reduce: replay,
            stamp: |new: NewEvent, seq, ts| new.stamp(seq, ts),
            check: validate,
            apply: backlot_model::state::apply,
            pre_copy: |stamped: &[Event], copies: &[PendingFile]| {
                crate::design_doc::verify_pending_entries(stamped, copies)
            },
            write_log,
            post_copy,
            migrate: backlot_model::migrate::migrate_event_value,
        },
    )?;
    Ok(events.remove(0))
}

/// One Hollywood event into Hollywood's own `events.jsonl` — the
/// overseer's ledger, its own seqs (D13).
#[track_caller]
pub fn append_hollywood<E, F>(
    dir: &Path,
    build: F,
) -> Result<HollywoodEvent, StoreError<E, HRefusal>>
where
    F: FnOnce(&HollywoodState, u64) -> Result<HPending, E>,
{
    let mut events =
        append_hollywood_many(dir, move |state, seq| build(state, seq).map(|p| vec![p]))?;
    Ok(events.remove(0))
}

/// Several Hollywood events under one lock — a proposal and the
/// `card.superseded` events that close the cards it replaces. Each
/// event is validated against what its predecessors leave, so the pair
/// can never land half-checked.
#[track_caller]
pub fn append_hollywood_many<E, F>(
    dir: &Path,
    build: F,
) -> Result<Vec<HollywoodEvent>, StoreError<E, HRefusal>>
where
    F: FnOnce(&HollywoodState, u64) -> Result<Vec<HPending>, E>,
{
    append_locked(
        dir,
        None,
        |state, seq, _| {
            build(state, seq).map(|v| {
                v.into_iter()
                    .map(|p| (p.event, p.files))
                    .collect::<Vec<_>>()
            })
        },
        AppendOps {
            reduce: hollywood::replay,
            stamp: |new: NewHollywoodEvent, seq, ts| new.stamp(seq, ts),
            check: hollywood::validate,
            apply: hollywood::apply,
            pre_copy: |_: &[HollywoodEvent], _: &[PendingFile]| Ok(()),
            write_log: write_events_file,
            post_copy: |_: &HollywoodState, _: &[HollywoodEvent]| {},
            migrate: backlot_model::migrate::migrate_hollywood_value,
        },
    )
}
