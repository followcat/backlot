//! B4 slice 5 + slice 6: the hub's record of the role documents it issued.
//!
//! At every machine-role launch and resume the stage makes a fresh random
//! token (128 bits, hex) and puts it in the role's environment as
//! `BACKLOT_ROLE_TOKEN`. `<rid>` is the first twelve hex characters of
//! `sha256(token)`; the role's documents are `bl.r.<rid>` (requests) and
//! `bl.a.<rid>` (answers). Only `<rid>` and the derived MAC verification key
//! `k = HMAC-SHA256(token, "backlot-role-v1")` are kept here — the token
//! itself never reaches the hub, the ledger, a log line or a document.
//!
//! The record lives in `<studio dir>/role-docs.json` (mode 0600) and is
//! rewritten on every launch and every handled request, so a restarted
//! stage still recognises the documents of roles that are already running.
//! Records without a valid `k` (from a stage started before slice 6) are
//! treated as retired. Each rid keeps its handled `req_id`s bounded in FIFO
//! insertion order (`MAX_ROLE_ACKS = 64` stored acks, pruned after 24 h, plus
//! a bounded 120 s active-window id set if > 64 requests occur inside one
//! timestamp window), so duplicates are answered without re-executing.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use backlot_model::req_wire::{DEDUPE_TTL_MS, REQ_FUTURE_SKEW_MS, REQ_TTL_MS};
use backlot_model::role_wire::{MAX_ROLE_ACKS, RoleAck, parse_hex_32, role_key_hex, role_rid};
use serde::{Deserialize, Serialize};

use crate::cli::Fail;

const ROLE_DOCS_FILE: &str = "role-docs.json";
const ROLE_DOCS_SCHEMA: &str = "backlot-role-docs/1";
const MAX_REPLAY_WINDOW: usize = 1024;
const REPLAY_WINDOW_MS: u64 = REQ_TTL_MS + REQ_FUTURE_SKEW_MS;

/// The one line a launch refuses with when the OS cannot supply randomness.
pub(crate) const NO_RANDOMNESS: &str = "no system randomness for the role token";

/// 128 bits of OS randomness as hex. There is **no** weaker fallback: a token
/// built from the clock and the pid is guessable, and a guessable token lets a
/// process forge a role's documents. When `/dev/urandom` cannot be read the
/// launch is refused with [`NO_RANDOMNESS`], never issued a weak token.
fn fresh_token() -> Result<String, Fail> {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read;
        if std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .is_ok()
        {
            return Ok(hex(&bytes));
        }
    }
    Err(Fail::refused(NO_RANDOMNESS))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// The hub's record of one issued role document pair.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleDocRecord {
    pub studio: String,
    pub role: String,
    /// The role's terminal name.
    pub terminal: String,
    /// The terminal address the launch answered, once it has.
    #[serde(default)]
    pub address: String,
    /// A monotonic launch counter, so launches are ordered per studio.
    pub launch_seq: u64,
    pub ts_ms: u64,
    /// Derived verification key `k = HMAC-SHA256(token, "backlot-role-v1")`
    /// as 64 lowercase hex characters. Absent on pre-slice-6 records, which
    /// are treated as retired. The token itself is never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k: Option<String>,
    /// Handled `req_id`s and the answer they got — the duplicate rule.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seen: BTreeMap<String, RoleAck>,
    /// Insertion order of `seen` keys for oldest-first eviction.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen_order: Vec<String>,
    /// Handled `req_id -> ts_ms` evicted from `seen` while still inside the
    /// 120 s `validate_timestamp` window, preventing replay when >64 requests
    /// arrive in one window.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recent_ids: BTreeMap<String, u64>,
}

impl fmt::Debug for RoleDocRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoleDocRecord")
            .field("studio", &self.studio)
            .field("role", &self.role)
            .field("terminal", &self.terminal)
            .field("address", &self.address)
            .field("launch_seq", &self.launch_seq)
            .field("ts_ms", &self.ts_ms)
            .field("k", &self.k.as_ref().map(|_| "[redacted]"))
            .field("seen_len", &self.seen.len())
            .field("recent_ids_len", &self.recent_ids.len())
            .finish()
    }
}

impl RoleDocRecord {
    /// Decode the 32-byte MAC verification key `k`, returning `None` when
    /// absent (pre-slice-6 record) or malformed (treated as retired).
    pub fn verification_key(&self) -> Option<[u8; 32]> {
        self.k.as_deref().and_then(parse_hex_32)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RoleDocsFile {
    schema: String,
    #[serde(default)]
    next_seq: u64,
    #[serde(default)]
    entries: BTreeMap<String, RoleDocRecord>,
}

impl Default for RoleDocsFile {
    fn default() -> Self {
        RoleDocsFile {
            schema: ROLE_DOCS_SCHEMA.into(),
            next_seq: 0,
            entries: BTreeMap::new(),
        }
    }
}

/// One studio's issued role documents, rebuilt from `<studio dir>/role-docs.json`.
pub struct RoleDocs {
    path: PathBuf,
    file: RoleDocsFile,
}

impl RoleDocs {
    /// Load a studio's role documents; a missing or unreadable file is an
    /// empty record, never an error (a stage restart over an old studio).
    /// Records without a valid `k` (from before slice 6) are treated as retired.
    pub fn load(studio_dir: &Path) -> RoleDocs {
        let path = studio_dir.join(ROLE_DOCS_FILE);
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(&path) {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
        let mut file = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<RoleDocsFile>(&text).unwrap_or_default(),
            Err(_) => RoleDocsFile::default(),
        };
        // A pre-slice-6 record without `k` (or with a malformed `k`) is
        // treated as retired; relaunching/resuming issues a fresh token.
        file.entries.retain(|_, e| e.verification_key().is_some());
        for entry in file.entries.values_mut() {
            sync_seen_order(entry);
        }
        RoleDocs { path, file }
    }

    /// Issue a fresh token for a launch and record its rid and derived
    /// verification key `k`. Any prior entry for the same `(studio, role)` is
    /// dropped: a relaunched role writes to its new rid, and the old document
    /// is ignored (only active issued rids are read). The token is returned for
    /// the role's env; it is never stored.
    pub fn issue(
        &mut self,
        studio: &str,
        role: &str,
        terminal: &str,
        ts_ms: u64,
    ) -> Result<(String, String), Fail> {
        // The token first: a launch with no OS randomness is refused before
        // any record is touched, so it leaves no half-written entry.
        let token = fresh_token()?;
        self.file
            .entries
            .retain(|_, e| !(e.studio == studio && e.role == role));
        let rid = role_rid(&token);
        let k = role_key_hex(&token);
        self.file.next_seq += 1;
        self.file.entries.insert(
            rid.clone(),
            RoleDocRecord {
                studio: studio.to_string(),
                role: role.to_string(),
                terminal: terminal.to_string(),
                address: String::new(),
                launch_seq: self.file.next_seq,
                ts_ms,
                k: Some(k),
                seen: BTreeMap::new(),
                seen_order: Vec::new(),
                recent_ids: BTreeMap::new(),
            },
        );
        self.save()?;
        Ok((rid, token))
    }

    /// The terminal address the launch answered, for the rid issued.
    pub fn set_address(&mut self, rid: &str, address: &str) {
        if let Some(entry) = self.file.entries.get_mut(rid) {
            entry.address = address.to_string();
            let _ = self.save();
        }
    }

    /// The rid issued for `(studio, role)`, when one stands.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn rid_for(&self, studio: &str, role: &str) -> Option<String> {
        self.file
            .entries
            .iter()
            .rev()
            .find(|(_, e)| e.studio == studio && e.role == role && !e.terminal.is_empty())
            .map(|(rid, _)| rid.clone())
    }

    /// The rid an entry is filed under — the document name's leaf.
    pub fn rid_of(&self, record: &RoleDocRecord) -> Option<&str> {
        self.file
            .entries
            .iter()
            .find(|(_, e)| *e == record)
            .map(|(rid, _)| rid.as_str())
    }

    /// Every issued record for one studio, in issue order.
    pub fn records(&self, studio: &str) -> Vec<RoleDocRecord> {
        let mut out: Vec<RoleDocRecord> = self
            .file
            .entries
            .values()
            .filter(|e| e.studio == studio)
            .cloned()
            .collect();
        out.sort_by_key(|e| e.launch_seq);
        out
    }

    /// Whether any role document stands (a hub studio issues none).
    pub fn is_empty(&self) -> bool {
        self.file.entries.is_empty()
    }

    /// One issued record by rid.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn record(&self, rid: &str) -> Option<&RoleDocRecord> {
        self.file.entries.get(rid)
    }

    /// The cached answer for a handled `req_id` on this rid.
    pub fn cached_ack(&self, rid: &str, req_id: &str) -> Option<RoleAck> {
        let entry = self.file.entries.get(rid)?;
        if let Some(ack) = entry.seen.get(req_id) {
            return Some(ack.clone());
        }
        entry
            .recent_ids
            .get(req_id)
            .map(|ts_ms| RoleAck::err(req_id, *ts_ms, "duplicate request"))
    }

    /// Remember a handled request's answer, so a duplicate is answered the
    /// same way and never appended twice. Bounded in insertion order at
    /// `MAX_ROLE_ACKS` (64) stored acks and pruned after `DEDUPE_TTL_MS` (24 h),
    /// with active-window ids (`REPLAY_WINDOW_MS`, 120 s) tracked up to
    /// `MAX_REPLAY_WINDOW` if >64 requests occur within one timestamp window.
    /// Persists immediately.
    pub fn remember(&mut self, rid: &str, ack: RoleAck) {
        if let Some(entry) = self.file.entries.get_mut(rid) {
            let now_ms = ack.ts_ms;
            let req_id = ack.req_id.clone();
            sync_seen_order(entry);

            let cutoff_24h = now_ms.saturating_sub(DEDUPE_TTL_MS);
            entry.seen.retain(|_, a| a.ts_ms >= cutoff_24h);
            entry.seen_order.retain(|id| entry.seen.contains_key(id));

            let cutoff_window = now_ms.saturating_sub(REPLAY_WINDOW_MS);
            entry.recent_ids.retain(|_, ts| *ts >= cutoff_window);

            entry.seen.insert(req_id.clone(), ack);
            entry.seen_order.retain(|id| id != &req_id);
            entry.seen_order.push(req_id);

            while entry.seen.len() > MAX_ROLE_ACKS {
                let oldest = if !entry.seen_order.is_empty() {
                    entry.seen_order.remove(0)
                } else if let Some(k) = entry.seen.keys().next().cloned() {
                    k
                } else {
                    break;
                };
                if let Some(evicted) = entry.seen.remove(&oldest)
                    && evicted.ts_ms >= cutoff_window
                {
                    record_recent_id(&mut entry.recent_ids, evicted.req_id, evicted.ts_ms);
                }
            }
        }
        let _ = self.save();
    }

    fn save(&self) -> Result<(), Fail> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| Fail::refused(format!("role docs dir: {e}")))?;
        }
        let body = serde_json::to_vec(&self.file)
            .map_err(|e| Fail::refused(format!("role docs encode: {e}")))?;
        let tmp = self.path.with_extension("json.tmp");
        write_private(&tmp, &body)?;
        std::fs::rename(&tmp, &self.path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            Fail::refused(format!("role docs rename: {e}"))
        })
    }
}

fn sync_seen_order(entry: &mut RoleDocRecord) {
    entry.seen_order.retain(|id| entry.seen.contains_key(id));
    if entry.seen_order.len() < entry.seen.len() {
        for key in entry.seen.keys() {
            if !entry.seen_order.iter().any(|id| id == key) {
                entry.seen_order.push(key.clone());
            }
        }
    }
}

fn record_recent_id(recent: &mut BTreeMap<String, u64>, req_id: String, ts_ms: u64) {
    recent.insert(req_id, ts_ms);
    while recent.len() > MAX_REPLAY_WINDOW {
        let Some(oldest) = recent
            .iter()
            .min_by_key(|(_, ts)| **ts)
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        recent.remove(&oldest);
    }
}

/// Write `body` at `path`, owner-only (mode 0600).
fn write_private(path: &Path, body: &[u8]) -> Result<(), Fail> {
    use std::io::Write as _;
    #[cfg(unix)]
    let _ = std::fs::remove_file(path);
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .map_err(|e| Fail::refused(format!("role docs open: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| Fail::refused(format!("role docs chmod: {e}")))?;
    }
    f.write_all(body)
        .map_err(|e| Fail::refused(format!("role docs write: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    #[test]
    fn a_fresh_token_hashes_to_a_twelve_hex_rid_and_is_not_stored() {
        let dir = TestDir::new("backlot-role-docs");
        let mut docs = RoleDocs::load(&dir);
        let (rid, token) = docs
            .issue("acme", "producer", "bl-acme-producer", 1)
            .expect("os randomness is available in a test");
        assert_eq!(rid.len(), 12);
        assert!(rid.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(rid, role_rid(&token));
        // The token is 128 bits, hex.
        assert_eq!(token.len(), 32);
        // The record keeps the rid and derived k, never the token.
        let record = docs.record(&rid).unwrap();
        assert_eq!(record.role, "producer");
        assert_eq!(record.k.as_deref(), Some(role_key_hex(&token).as_str()));
        assert!(!serde_json::to_string(record).unwrap().contains(&token));
        // Debug output redacts `k`.
        let dbg = format!("{record:?}");
        assert!(!dbg.contains(record.k.as_deref().unwrap()));
        assert!(!dbg.contains(&token));
    }

    #[test]
    fn a_relaunched_role_replaces_its_rid() {
        let dir = TestDir::new("backlot-role-docs");
        let mut docs = RoleDocs::load(&dir);
        let (old, _) = docs
            .issue("acme", "producer", "bl-acme-producer", 1)
            .unwrap();
        let (new, _) = docs
            .issue("acme", "producer", "bl-acme-producer", 2)
            .unwrap();
        assert_ne!(old, new);
        assert!(docs.record(&old).is_none(), "the old rid is dropped");
        assert_eq!(docs.rid_for("acme", "producer"), Some(new));
    }

    #[test]
    fn a_remembered_ack_is_returned_for_a_duplicate() {
        let dir = TestDir::new("backlot-role-docs");
        let mut docs = RoleDocs::load(&dir);
        let (rid, _) = docs
            .issue("acme", "producer", "bl-acme-producer", 1)
            .unwrap();
        let ack = RoleAck::ok_text("req-1", 1, "done");
        docs.remember(&rid, ack.clone());
        assert_eq!(docs.cached_ack(&rid, "req-1"), Some(ack));
    }

    #[test]
    fn seen_evicts_oldest_in_insertion_order_and_retains_active_window_ids() {
        let dir = TestDir::new("backlot-role-docs");
        let mut docs = RoleDocs::load(&dir);
        let (rid, _) = docs
            .issue("acme", "producer", "bl-acme-producer", 1)
            .unwrap();
        let now = 1_000_000_u64;
        // Insert 65 requests whose ids are reverse-alphabetical so lexicographic
        // eviction would have dropped the newest entry (`req-000`), whereas FIFO
        // drops `req-064` (the first inserted) and tracks it in `recent_ids`.
        for i in (0..=MAX_ROLE_ACKS).rev() {
            docs.remember(&rid, RoleAck::ok_text(format!("req-{i:03}"), now, "ok"));
        }
        let rec = docs.record(&rid).unwrap();
        assert_eq!(rec.seen.len(), MAX_ROLE_ACKS);
        assert!(rec.seen.contains_key("req-000"), "newest stays in seen");
        assert!(!rec.seen.contains_key("req-064"), "oldest left seen");
        // Still inside the 120s window, so `cached_ack` refuses replay.
        assert!(docs.cached_ack(&rid, "req-064").is_some());
        // Once >120s elapses, `recent_ids` prunes the expired entry.
        docs.remember(
            &rid,
            RoleAck::ok_text("later", now + REPLAY_WINDOW_MS + 1, "ok"),
        );
        let rec = docs.record(&rid).unwrap();
        assert!(rec.recent_ids.is_empty());
    }

    #[test]
    fn a_record_without_k_on_disk_is_retired_on_load() {
        let dir = TestDir::new("backlot-role-docs");
        let pre_slice6 = serde_json::json!({
            "schema": "backlot-role-docs/1",
            "next_seq": 1,
            "entries": {
                "0123456789ab": {
                    "studio": "acme",
                    "role": "producer",
                    "terminal": "bl-acme-producer",
                    "address": "host-b/t1",
                    "launch_seq": 1,
                    "ts_ms": 100
                }
            }
        });
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(ROLE_DOCS_FILE),
            serde_json::to_vec(&pre_slice6).unwrap(),
        )
        .unwrap();

        let docs = RoleDocs::load(&dir);
        assert!(docs.record("0123456789ab").is_none());
        assert!(docs.records("acme").is_empty());
        assert!(docs.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn role_docs_file_is_mode_0600_even_with_stale_tmp() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("backlot-role-docs-mode");
        std::fs::create_dir_all(&dir).unwrap();
        let tmp_path = dir.join("role-docs.json.tmp");
        std::fs::write(&tmp_path, b"stale").unwrap();
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let mut docs = RoleDocs::load(&dir);
        docs.issue("acme", "producer", "bl-acme-producer", 1)
            .unwrap();
        let mode = std::fs::metadata(dir.join(ROLE_DOCS_FILE))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    /// The launch's refusal maps the no-randomness failure to its own line,
    /// never a panic and never a weak token. The mapping is tested directly —
    /// `/dev/urandom` is not faked.
    #[test]
    fn a_launch_without_randomness_refuses_with_its_own_line() {
        let refusal = Fail::refused(NO_RANDOMNESS);
        assert_eq!(refusal.message(), "no system randomness for the role token");
        // The launch's refusal path names the reason as attention detail.
        let detail = crate::act::launch_token_refusal(&refusal);
        assert!(detail.contains("randomness"), "{detail}");
    }
}
