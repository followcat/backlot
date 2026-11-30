//! B4 slice 5: the hub's record of the role documents it issued.
//!
//! At every machine-role launch and resume the stage makes a fresh random
//! token (128 bits, hex) and puts it in the role's environment as
//! `BACKLOT_ROLE_TOKEN`. `<rid>` is the first twelve hex characters of
//! `sha256(token)`; the role's documents are `bl.r.<rid>` (requests) and
//! `bl.a.<rid>` (answers). Only `<rid>` is kept here — the token itself
//! never reaches the hub, the ledger, a log line or a document.
//!
//! The record lives in `<studio dir>/role-docs.json` (mode 0600) and is
//! rewritten on every launch and every handled request, so a restarted
//! stage still recognises the documents of roles that are already running.
//! It also keeps each rid's handled `req_id`s with the answer they got, so
//! a duplicate request is answered again but never appended twice.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::role_wire::{MAX_ROLE_ACKS, RoleAck, role_rid};
use serde::{Deserialize, Serialize};

use crate::cli::Fail;

const ROLE_DOCS_FILE: &str = "role-docs.json";
const ROLE_DOCS_SCHEMA: &str = "backlot-role-docs/1";

fn fresh_token() -> String {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read;
        if std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .is_ok()
        {
            return hex(&bytes);
        }
    }
    // Uniqueness only, never secrecy — the same fallback the runner
    // session ids use when there is no `/dev/urandom`.
    use std::hash::{Hash, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = || {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            nanos,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
        )
            .hash(&mut h);
        h.finish().to_le_bytes()
    };
    let (a, b) = (seed(), seed());
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a);
    out[8..].copy_from_slice(&b);
    hex(&out)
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleDocRecord {
    pub studio: String,
    pub role: String,
    /// The role's terminal name.
    pub terminal: String,
    /// The terminal address the launch answered, once it has.
    #[serde(default)]
    pub address: String,
    /// A monotonic launch counter, so slice 6 can order a role's launches.
    pub launch_seq: u64,
    pub ts_ms: u64,
    /// Handled `req_id`s and the answer they got — the duplicate rule.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seen: BTreeMap<String, RoleAck>,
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
    pub fn load(studio_dir: &Path) -> RoleDocs {
        let path = studio_dir.join(ROLE_DOCS_FILE);
        let file = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<RoleDocsFile>(&text).unwrap_or_default(),
            Err(_) => RoleDocsFile::default(),
        };
        RoleDocs { path, file }
    }

    /// Issue a fresh token for a launch and record its rid. Any prior entry
    /// for the same `(studio, role)` is dropped: a relaunched role writes to
    /// its new rid, and the old document is ignored (only issued rids are
    /// read). The token is returned for the role's env; it is never stored.
    pub fn issue(
        &mut self,
        studio: &str,
        role: &str,
        terminal: &str,
        ts_ms: u64,
    ) -> (String, String) {
        self.file
            .entries
            .retain(|_, e| !(e.studio == studio && e.role == role));
        let token = fresh_token();
        let rid = role_rid(&token);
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
                seen: BTreeMap::new(),
            },
        );
        let _ = self.save();
        (rid, token)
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
        self.file
            .entries
            .get(rid)
            .and_then(|e| e.seen.get(req_id))
            .cloned()
    }

    /// Remember a handled request's answer, so a duplicate is answered the
    /// same way and never appended twice. Persists immediately.
    pub fn remember(&mut self, rid: &str, ack: RoleAck) {
        if let Some(entry) = self.file.entries.get_mut(rid) {
            entry.seen.insert(ack.req_id.clone(), ack);
            while entry.seen.len() > MAX_ROLE_ACKS {
                let first = entry.seen.keys().next().cloned();
                match first {
                    Some(k) => {
                        entry.seen.remove(&k);
                    }
                    None => break,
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

/// Write `body` at `path`, owner-only (mode 0600).
fn write_private(path: &Path, body: &[u8]) -> Result<(), Fail> {
    use std::io::Write as _;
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
        let (rid, token) = docs.issue("acme", "producer", "bl-acme-producer", 1);
        assert_eq!(rid.len(), 12);
        assert!(rid.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(rid, role_rid(&token));
        // The token is 128 bits, hex.
        assert_eq!(token.len(), 32);
        // The record keeps the rid, never the token.
        let record = docs.record(&rid).unwrap();
        assert_eq!(record.role, "producer");
        assert!(!serde_json::to_string(record).unwrap().contains(&token));
    }

    #[test]
    fn a_relaunched_role_replaces_its_rid() {
        let dir = TestDir::new("backlot-role-docs");
        let mut docs = RoleDocs::load(&dir);
        let (old, _) = docs.issue("acme", "producer", "bl-acme-producer", 1);
        let (new, _) = docs.issue("acme", "producer", "bl-acme-producer", 2);
        assert_ne!(old, new);
        assert!(docs.record(&old).is_none(), "the old rid is dropped");
        assert_eq!(docs.rid_for("acme", "producer"), Some(new));
    }

    #[test]
    fn a_remembered_ack_is_returned_for_a_duplicate() {
        let dir = TestDir::new("backlot-role-docs");
        let mut docs = RoleDocs::load(&dir);
        let (rid, _) = docs.issue("acme", "producer", "bl-acme-producer", 1);
        let ack = RoleAck::ok_text("req-1", 1, "done");
        docs.remember(&rid, ack.clone());
        assert_eq!(docs.cached_ack(&rid, "req-1"), Some(ack));
    }
}
