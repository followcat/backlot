//! Per-role document wire (B4 slice 5 + slice 6): a machine role appends its
//! ledger requests to `bl.r.<rid>` on its own core and reads the answers from
//! `bl.a.<rid>`; the hub stage drains the request and writes the ledger.
//!
//! The pair is the same request/result shape as `plugin.backlot.req` /
//! `plugin.backlot.res`, but per role: `<rid>` is the first twelve hex
//! characters of `sha256(token)`, the token living only in the role's
//! environment. The hub never sees the token, only `<rid>` and the derived
//! verification key `k = HMAC-SHA256(token, "backlot-role-v1")`.
//!
//! Each envelope carries `mac = HMAC-SHA256(k, canonical(req_id, ts_ms, rid, action))`
//! encoded as 64 lowercase hex characters and verified in constant time before
//! parsing or executing the action.
//!
//! Additive-only: an unknown action tag yields a single error answer ack,
//! never a wedged queue. Bodies (`--report`, `--file`, `--text`) travel as
//! text inside the envelope; one body is capped at [`MAX_ROLE_BODY_BYTES`].
//! A body read from a file also carries that file's basename ([`RoleBody`]),
//! so the hub stages it under the same name the local verb records.

use std::collections::BTreeMap;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

use crate::design::DesignSlot;
use crate::event::{
    ApprovalDecision, Check, PlanKind, Priority, RefusalDisposition, TaskStateChange, Verdict,
};
use crate::usage::Usage;

type HmacSha256 = Hmac<Sha256>;

/// The request document name prefix: `bl.r.<rid>`.
pub const ROLE_REQ_PREFIX: &str = "bl.r.";
/// The answer document name prefix: `bl.a.<rid>`.
pub const ROLE_ACK_PREFIX: &str = "bl.a.";

pub const ROLE_REQ_SCHEMA: &str = "backlot-role-req/1";
pub const ROLE_ACK_SCHEMA: &str = "backlot-role-res/1";

/// Requests queued in one role's document before the role is told "busy".
pub const MAX_ROLE_QUEUE: usize = 32;
/// Answers kept in one role's answer document.
pub const MAX_ROLE_ACKS: usize = 64;
/// One body (`--report`, `--file`, `--text`) — 256 KiB.
pub const MAX_ROLE_BODY_BYTES: usize = 256 * 1024;
/// The core's document value limit, kept in step with `req_wire`.
pub const ROLE_DOC_MAX_BYTES: usize = 1_048_576;

/// Hex digits in a role id.
pub const RID_LEN: usize = 12;

/// Domain tag for deriving the per-launch 32-byte MAC verification key `k`
/// from `BACKLOT_ROLE_TOKEN`: `k = HMAC-SHA256(token, ROLE_KEY_DOMAIN)`.
pub const ROLE_KEY_DOMAIN: &[u8] = b"backlot-role-v1";

/// Domain prefix for the canonical envelope MAC input (B4 slice 6).
pub const ROLE_MAC_DOMAIN: &[u8] = b"backlot-role-mac/1\0";

/// `<rid>` for a role token: the first [`RID_LEN`] hex characters of
/// `sha256(token)`. The token never leaves the role; only this is stored.
pub fn role_rid(token: &str) -> String {
    let hex = crate::hollywood::sha256_hex(token.as_bytes());
    hex[..RID_LEN].to_string()
}

/// Derive the 32-byte verification key `k = HMAC-SHA256(token, "backlot-role-v1")`.
///
/// Using HMAC-SHA256 with `token` as key and `"backlot-role-v1"` as the domain
/// message domain-separates `k` from `role_rid(token)` (raw `sha256(token)`),
/// reuses the vetted HMAC-SHA256 primitive, and reveals neither `token` nor
/// `k` from `rid`.
pub fn role_key(token: &str) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(token.as_bytes()).expect("HMAC accepts any key size");
    mac.update(ROLE_KEY_DOMAIN);
    mac.finalize().into_bytes().into()
}

/// Lowercase 64-hex-digit representation of `role_key(token)` for hub storage
/// in `<studio dir>/role-docs.json` (mode `0600`).
pub fn role_key_hex(token: &str) -> String {
    encode_hex(&role_key(token))
}

/// Parse a 64-character lowercase hex key or MAC tag into raw 32 bytes.
pub fn parse_hex_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; 32];
    for (dst, pair) in out.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *dst = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Canonical compact UTF-8 JSON serialization for a JSON value: object keys are
/// explicitly sorted lexicographically by UTF-8 byte order with no whitespace,
/// so the byte encoding is invariant across JSON round-trips.
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_canonical_json(value, &mut out);
    out
}

fn write_canonical_json(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(n) => {
            let _ = serde_json::to_writer(&mut *out, n);
        }
        Value::String(s) => {
            let _ = serde_json::to_writer(&mut *out, s);
        }
        Value::Array(arr) => {
            out.push(b'[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_canonical_json(item, out);
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(a, _)| *a);
            out.push(b'{');
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                let _ = serde_json::to_writer(&mut *out, k);
                out.push(b':');
                write_canonical_json(v, out);
            }
            out.push(b'}');
        }
    }
}

/// Canonical byte encoding signed by [`RoleEnvelope`]:
///
/// ```text
/// "backlot-role-mac/1\0"
///   || u64_be(req_id.len()) || req_id_utf8
///   || u64_be(ts_ms)
///   || u64_be(rid.len())    || rid_utf8
///   || u64_be(action_bytes.len()) || canonical_json_bytes(action)
/// ```
///
/// Every variable-length field is 8-byte big-endian length-prefixed so no
/// boundary ambiguity or delimiter injection is possible.
pub fn canonical_mac_input(req_id: &str, ts_ms: u64, rid: &str, action: &Value) -> Vec<u8> {
    let action_bytes = canonical_json_bytes(action);
    let cap = ROLE_MAC_DOMAIN.len() + 8 + req_id.len() + 8 + 8 + rid.len() + 8 + action_bytes.len();
    let mut out = Vec::with_capacity(cap);
    out.extend_from_slice(ROLE_MAC_DOMAIN);
    out.extend_from_slice(&(req_id.len() as u64).to_be_bytes());
    out.extend_from_slice(req_id.as_bytes());
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out.extend_from_slice(&(rid.len() as u64).to_be_bytes());
    out.extend_from_slice(rid.as_bytes());
    out.extend_from_slice(&(action_bytes.len() as u64).to_be_bytes());
    out.extend_from_slice(&action_bytes);
    out
}

/// Compute `HMAC-SHA256(k, canonical(req_id, ts_ms, rid, action))` as 32 bytes.
pub fn compute_mac(
    key: &[u8; 32],
    req_id: &str,
    ts_ms: u64,
    rid: &str,
    action: &Value,
) -> [u8; 32] {
    let input = canonical_mac_input(req_id, ts_ms, rid, action);
    let mut mac = HmacSha256::new_from_slice(key).expect("32-byte key is valid for HMAC-SHA256");
    mac.update(&input);
    mac.finalize().into_bytes().into()
}

/// Compute the lowercase 64-hex-digit MAC tag for an envelope.
pub fn compute_mac_hex(
    key: &[u8; 32],
    req_id: &str,
    ts_ms: u64,
    rid: &str,
    action: &Value,
) -> String {
    encode_hex(&compute_mac(key, req_id, ts_ms, rid, action))
}

/// Constant-time MAC verification over `(req_id, ts_ms, rid, action)`.
/// Uses `hmac::Mac::verify_slice` (`subtle::ConstantTimeEq` internally).
pub fn verify_mac(
    key: &[u8; 32],
    req_id: &str,
    ts_ms: u64,
    rid: &str,
    action: &Value,
    mac_hex: Option<&str>,
) -> bool {
    let Some(tag) = mac_hex.and_then(parse_hex_32) else {
        return false;
    };
    let input = canonical_mac_input(req_id, ts_ms, rid, action);
    let mut mac = HmacSha256::new_from_slice(key).expect("32-byte key is valid for HMAC-SHA256");
    mac.update(&input);
    mac.verify_slice(&tag).is_ok()
}

/// The request document name for `rid`: `bl.r.<rid>`.
pub fn role_req_doc(rid: &str) -> String {
    format!("{ROLE_REQ_PREFIX}{rid}")
}

/// The answer document name for `rid`: `bl.a.<rid>`.
pub fn role_ack_doc(rid: &str) -> String {
    format!("{ROLE_ACK_PREFIX}{rid}")
}

/// Whether `rid` is a well-formed role id (twelve lowercase hex digits) —
/// checked before any name is built so a bad id can never spell a document
/// that collides with another.
pub fn valid_rid(rid: &str) -> bool {
    rid.len() == RID_LEN && rid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The request document written by one role (`bl.r.<rid>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleReqDoc {
    pub schema: String,
    #[serde(default)]
    pub queue: Vec<Value>,
}

impl Default for RoleReqDoc {
    fn default() -> Self {
        RoleReqDoc {
            schema: ROLE_REQ_SCHEMA.into(),
            queue: Vec::new(),
        }
    }
}

/// One queued request in a role's document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleEnvelope {
    pub req_id: String,
    pub ts_ms: u64,
    /// A serialized [`RoleAction`]; kept opaque so an unknown action tag
    /// answers one error ack instead of failing the whole queue, and so the
    /// hub verifies [`Self::mac`] before parsing the action.
    pub action: Value,
    /// `HMAC-SHA256(k, canonical(req_id, ts_ms, rid, action))` as 64
    /// lowercase hex characters (B4 slice 6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
}

impl RoleEnvelope {
    /// Build an unsigned envelope (used only for structural/negative tests;
    /// live role requests must use [`Self::signed`]).
    pub fn new(
        req_id: impl Into<String>,
        ts_ms: u64,
        action: &RoleAction,
    ) -> Result<Self, serde_json::Error> {
        Ok(RoleEnvelope {
            req_id: req_id.into(),
            ts_ms,
            action: serde_json::to_value(action)?,
            mac: None,
        })
    }

    /// Build a signed envelope authenticated under `key` and bound to `rid`.
    pub fn signed(
        req_id: impl Into<String>,
        ts_ms: u64,
        rid: &str,
        key: &[u8; 32],
        action: &RoleAction,
    ) -> Result<Self, serde_json::Error> {
        let req_id = req_id.into();
        let action_val = serde_json::to_value(action)?;
        let mac = compute_mac_hex(key, &req_id, ts_ms, rid, &action_val);
        Ok(RoleEnvelope {
            req_id,
            ts_ms,
            action: action_val,
            mac: Some(mac),
        })
    }

    /// Verify [`Self::mac`] in constant time against `key` and `rid` before
    /// parsing [`Self::action`].
    pub fn verify_mac(&self, key: &[u8; 32], rid: &str) -> bool {
        verify_mac(
            key,
            &self.req_id,
            self.ts_ms,
            rid,
            &self.action,
            self.mac.as_deref(),
        )
    }

    pub fn parse_action(&self) -> Result<RoleAction, String> {
        serde_json::from_value::<RoleAction>(self.action.clone())
            .map_err(|e| format!("unsupported or malformed role action: {e}"))
    }
}

/// The answer document written by the hub (`bl.a.<rid>`).
///
/// An ack's `result` is `{"text": "<what the local verb would print>"}`;
/// a read's text is the verbatim output (JSON included).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleAckDoc {
    pub schema: String,
    #[serde(default)]
    pub acks: Vec<RoleAck>,
}

impl Default for RoleAckDoc {
    fn default() -> Self {
        RoleAckDoc {
            schema: ROLE_ACK_SCHEMA.into(),
            acks: Vec::new(),
        }
    }
}

/// One answer in a role's answer document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleAck {
    pub req_id: String,
    pub ts_ms: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RoleAck {
    /// A success answer carrying the verb's printed text.
    pub fn ok_text(req_id: impl Into<String>, ts_ms: u64, text: impl Into<String>) -> Self {
        RoleAck {
            req_id: req_id.into(),
            ts_ms,
            ok: true,
            result: Some(serde_json::json!({ "text": text.into() })),
            error: None,
        }
    }

    /// A refusal answer carrying its one-line message.
    pub fn err(req_id: impl Into<String>, ts_ms: u64, error: impl Into<String>) -> Self {
        RoleAck {
            req_id: req_id.into(),
            ts_ms,
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }

    /// The text a successful answer carries, if any.
    pub fn text(&self) -> Option<&str> {
        self.result
            .as_ref()
            .and_then(|r| r.get("text"))
            .and_then(Value::as_str)
    }
}

/// A body read from a file, carried with its basename so the hub stages it
/// under the same name the local verb records (`commands::copy_to` takes the
/// recorded leaf from the source file name). A `--text`/`--stdin` body has no
/// name: `name` is `None` and the hub stages it under the same name the local
/// CLI does for those sources.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleBody {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl RoleBody {
    /// A body read from a file, carrying its basename.
    pub fn named(text: impl Into<String>, name: impl Into<String>) -> Self {
        RoleBody {
            text: text.into(),
            name: Some(name.into()),
        }
    }

    /// A body with no source file (`--text`, `--stdin`).
    pub fn unnamed(text: impl Into<String>) -> Self {
        RoleBody {
            text: text.into(),
            name: None,
        }
    }

    /// The body text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The carried basename, if the body came from a file.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// Whether `name` is a usable body basename: a bare leaf with no directory
/// part, no `..`, no control character, and at most [`MAX_BODY_NAME_CHARS`]
/// characters. A hand-built request naming anything else is refused before
/// the hub stages a file under it.
pub fn valid_body_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_BODY_NAME_CHARS
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
        && !name.starts_with('.')
}

/// The most characters a carried body basename may have.
pub const MAX_BODY_NAME_CHARS: usize = 200;

/// One ledger verb a role may run through its own document pair. These are
/// the verbs the role CLI executes locally today, carried as content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RoleAction {
    /// `deliver --task <t> [--commits A..B] --report <file>`.
    Deliver {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commits: Option<String>,
        report: RoleBody,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<Check>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
    },
    /// `progress --file <file>` / `progress "<text>"`.
    Progress {
        text: String,
        /// Like `role.progress` itself: `kind` is this enum's tag, so
        /// the note's kind is spelled `progress_kind`. The default
        /// `note` is never written.
        #[serde(
            default,
            skip_serializing_if = "crate::progress::ProgressKind::is_note"
        )]
        progress_kind: crate::progress::ProgressKind,
    },
    /// `tell <role> --file <file> [--ask] [--note] [--answer <seq>]`.
    Tell {
        role: String,
        text: RoleBody,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ask: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        note: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<u64>,
    },
    /// `ask --file <file>`.
    Ask { text: RoleBody },
    /// `block --reason <r>`.
    Block {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        reason: String,
    },
    /// `review --task <t> --delivery <n> --verdict <v> --conclusion <c>
    /// [--findings <json>] [--upstream-changes <json>] [--follow-ups <json>]`.
    Review {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        delivery: u32,
        verdict: Verdict,
        conclusion: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        findings: Option<RoleBody>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upstream_changes: Option<RoleBody>,
        /// Low-severity polish recorded beside an accepted verdict.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow_ups: Option<RoleBody>,
    },
    /// `finding --task <t> --delivery <n> --findings <json>`.
    Finding {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        delivery: u32,
        findings: RoleBody,
    },
    /// `verdict [--task <t>] --verdict pass|changes-requested --report <f|-> [--findings <json>]
    /// [--follow-ups <json>]`.
    Verdict {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        verdict: crate::supervise::AuditVerdict,
        report: RoleBody,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        findings: Option<RoleBody>,
        /// Low-severity polish recorded beside a passing verdict.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow_ups: Option<RoleBody>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
    },
    /// `dispute --task <t> --reason <r>`.
    Dispute {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        reason: String,
    },
    /// `task supervise --task <t>`.
    TaskSupervise { task: String },
    /// `task new --title <t> --kind <k> --acceptance-file <file> [--supervised]`.
    TaskNew {
        title: String,
        task_kind: String,
        acceptance: RoleBody,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        depends_on: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        supervised: bool,
    },
    /// `task pause|resume|abandon --task <t> --reason <r>`.
    TaskState {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        change: TaskStateChange,
        reason: String,
    },
    /// `cast --task <t> --actor <name> --reason <r> [--priority <p>]
    /// [--readonly]`.
    Cast {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        actor: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<Priority>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        readonly: bool,
    },
    /// `report --node <n> --file <file>`.
    Report { node: String, text: RoleBody },
    /// `status [--json] [--all] [--full]` — a read answered by the hub
    /// verbatim. `--full` asks for the complete ledger state (S1-d);
    /// the default JSON leaves out pure bookkeeping history.
    Status {
        json: bool,
        all: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full: bool,
    },
    /// `records [--json] [--all] [--kind <k>]` — a read.
    Records {
        json: bool,
        all: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        record_kind: Option<String>,
    },
    /// `msg show <seq> [--json]` — a read.
    MsgShow { seq: u64, json: bool },
    /// `card show <id>` — a read the hub serves from its own ledger.
    CardShow { id: u64 },

    // -- B4 slice 5b: the rest of a role's verbs. -----------------------
    /// `design open [--req <n>] [--suggest-skip --reason <r>]`.
    DesignOpen {
        req: Option<u32>,
        suggest_skip: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// `design write --slot <slot> --file <f> [--refs <seqs>]
    /// [--question <json>] [--questions-file <f>] [--checks-file <f>].
    ///
    /// The `--file` body, and a `--questions-file`/`--checks-file` body,
    /// travel as [`RoleBody`] inside `files`; the runner reads them on the
    /// machine and stages them on the hub under their own names. `questions`
    /// carries the inline `--question` JSON strings verbatim.
    DesignWrite {
        slot: DesignSlot,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refs: Vec<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        questions: Vec<String>,
        body: RoleBody,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        files: BTreeMap<String, RoleBody>,
    },
    /// `design supplement --file <f> --refs <seqs>`.
    DesignSupplement { body: RoleBody, refs: Vec<u64> },
    /// `design note --from user --file <f>`.
    DesignNote { body: RoleBody },
    /// `design next`.
    DesignNext,
    /// `design show [--version <n>] [--round <n>] [--json]` — a read.
    DesignShow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        round: Option<u32>,
        json: bool,
    },

    /// `decide --id <id> --file <f> [--supersedes <id>] [--notify <roles>]`.
    Decide {
        id: String,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supersedes: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notify: Option<String>,
    },

    /// `req revise --file <f> --summary <s>`.
    ReqRevise { body: String, summary: String },
    /// `plan request`.
    PlanRequest,
    /// `plan publish --kind <k> --file <f>`.
    PlanPublish { plan_kind: PlanKind, body: RoleBody },
    /// `dispatch --file <f>`.
    Dispatch { body: RoleBody },

    /// `halt --reason <r>`.
    Halt { reason: String },
    /// `resume [--note <n>] [--false-positive]`.
    Resume {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        false_positive: bool,
    },

    /// `repo-note propose --id <id> --text <t> --why <w>`.
    RepoNotePropose {
        id: String,
        text: String,
        why: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    /// `priority --task <t> --level <l>`.
    Priority {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        level: Priority,
    },
    /// `correct --event <seq> --reason <r> --set <k=v>…`.
    Correct {
        event: u64,
        reason: String,
        set: BTreeMap<String, String>,
    },
    /// `close --person <p>`.
    Close { person: String },
    /// `reopen --person <p>`.
    Reopen { person: String },
    /// `attention clear <seq>`.
    AttentionClear { target: u64 },
    /// `report show --file <relpath>` — a read the hub answers verbatim.
    ReportShow { file: String },
    /// Machine guard refusal recorded on the hub (`role.refused` + attention).
    GuardRefused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        command: String,
        cwd: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<String>,
        disposition: RefusalDisposition,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hosts: Vec<String>,
    },
    /// `ask --run [--evidence] [--why <why>] [--cwd <dir>] -- <argv…>`.
    AskRun {
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "crate::event::is_false")]
        evidence: bool,
    },
    /// `ask --prompt <role> --advise allow|deny --why <why>`.
    AskPrompt {
        role: String,
        advise: ApprovalDecision,
        why: String,
    },
    /// `ask --remote <host>[,<host>] [--why <why>]`.
    AskRemote {
        hosts: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
}

impl RoleAction {
    /// Whether this action only reads the ledger (answered without an append).
    pub fn is_read(&self) -> bool {
        matches!(
            self,
            RoleAction::Status { .. }
                | RoleAction::Records { .. }
                | RoleAction::MsgShow { .. }
                | RoleAction::CardShow { .. }
                | RoleAction::DesignShow { .. }
                | RoleAction::ReportShow { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rid_is_twelve_hex_and_spells_a_valid_document_name() {
        let rid = role_rid("0123456789abcdef0123456789abcdef");
        assert_eq!(rid.len(), RID_LEN);
        assert!(valid_rid(&rid));
        // `bl.r.<rid>` and `bl.a.<rid>` both fit the core's name rule.
        assert!(crate::req_wire::is_valid_doc_name(&role_req_doc(&rid)));
        assert!(crate::req_wire::is_valid_doc_name(&role_ack_doc(&rid)));
        assert!(role_req_doc(&rid).starts_with("bl.r."));
        assert!(role_ack_doc(&rid).starts_with("bl.a."));
    }

    #[test]
    fn a_bad_rid_is_refused_before_a_name_is_built() {
        for bad in [
            "",
            "0123",
            "0123456789ABCD",
            "0123456789zz",
            "0123456789abc",
        ] {
            assert!(!valid_rid(bad), "{bad:?}");
        }
    }

    #[test]
    fn actions_round_trip_through_the_envelope() {
        let action = RoleAction::Deliver {
            task: Some("t1".into()),
            commits: Some("a..b".into()),
            report: RoleBody::named("body", "report.md"),
            checks: Vec::new(),
            usage: None,
        };
        let env = RoleEnvelope::new("req-1", 5, &action).unwrap();
        assert_eq!(env.parse_action().unwrap(), action);
    }

    /// A small body for the round-trip cases below.
    fn body(text: &str) -> RoleBody {
        RoleBody::named(text, "f.md")
    }

    #[test]
    fn review_and_verdict_carry_optional_follow_ups() {
        let follow_ups = body("[{\"id\":\"fu-a\"}]");
        for action in [
            RoleAction::Review {
                task: Some("t1".into()),
                delivery: 1,
                verdict: Verdict::Accepted,
                conclusion: "good".into(),
                findings: None,
                upstream_changes: None,
                follow_ups: Some(follow_ups.clone()),
            },
            RoleAction::Verdict {
                task: Some("t2".into()),
                verdict: crate::supervise::AuditVerdict::Pass,
                report: body("report"),
                findings: None,
                follow_ups: Some(follow_ups.clone()),
                usage: None,
            },
        ] {
            let mut value = serde_json::to_value(&action).unwrap();
            assert_eq!(
                serde_json::from_value::<RoleAction>(value.clone()).unwrap(),
                action
            );
            value.as_object_mut().unwrap().remove("follow_ups");
            let legacy = serde_json::from_value::<RoleAction>(value).unwrap();
            let carried = match &legacy {
                RoleAction::Review { follow_ups, .. } | RoleAction::Verdict { follow_ups, .. } => {
                    follow_ups.clone()
                }
                other => panic!("{other:?}"),
            };
            assert!(carried.is_none(), "omitted follow-ups must default to None");
        }
    }

    #[test]
    fn the_slice_5b_actions_round_trip_through_the_envelope() {
        let mut files = BTreeMap::new();
        files.insert("questions".to_string(), body("[]"));
        let actions = vec![
            RoleAction::DesignOpen {
                req: Some(2),
                suggest_skip: true,
                reason: Some("tiny fix".into()),
            },
            RoleAction::DesignWrite {
                slot: DesignSlot::Summary,
                refs: vec![3, 4],
                questions: vec![r#"{"id":"Q1"}"#.into()],
                body: body("summary"),
                files,
            },
            RoleAction::DesignSupplement {
                body: body("supp"),
                refs: vec![7],
            },
            RoleAction::DesignNote {
                body: RoleBody::unnamed("note"),
            },
            RoleAction::DesignNext,
            RoleAction::DesignShow {
                version: Some(1),
                round: None,
                json: true,
            },
            RoleAction::Decide {
                id: "AD-1".into(),
                body: "decided".into(),
                supersedes: Some("AD-0".into()),
                notify: Some("writer,director".into()),
            },
            RoleAction::ReqRevise {
                body: "req".into(),
                summary: "first".into(),
            },
            RoleAction::PlanRequest,
            RoleAction::PlanPublish {
                plan_kind: PlanKind::Plan,
                body: body("plan"),
            },
            RoleAction::Dispatch {
                body: body("dispatch"),
            },
            RoleAction::Halt {
                reason: "wrong base".into(),
            },
            RoleAction::Resume {
                note: Some("rebased".into()),
                false_positive: true,
            },
            RoleAction::RepoNotePropose {
                id: "build-cmd".into(),
                text: "run the farm first".into(),
                why: "seen failing".into(),
                member: None,
                repo: None,
            },
            RoleAction::Priority {
                task: Some("t1".into()),
                level: Priority::High,
            },
            RoleAction::Correct {
                event: 9,
                reason: "typo".into(),
                set: BTreeMap::from([("title".to_string(), "new".to_string())]),
            },
            RoleAction::Close {
                person: "actor-t1-c1".into(),
            },
            RoleAction::Reopen {
                person: "actor-t1-c1".into(),
            },
            RoleAction::AttentionClear { target: 5 },
            RoleAction::ReportShow {
                file: "reports/1-report.md".into(),
            },
            RoleAction::GuardRefused {
                task: Some("t1".into()),
                command: "git push origin main".into(),
                cwd: "/m/work/t1".into(),
                argv: vec!["git".into(), "push".into(), "origin".into(), "main".into()],
                rule: Some("protected branch".into()),
                disposition: RefusalDisposition::Refused,
                session: Some("conv-1".into()),
                hosts: Vec::new(),
            },
            RoleAction::AskRun {
                argv: vec![
                    "git".into(),
                    "push".into(),
                    "origin".into(),
                    "HEAD:main".into(),
                ],
                why: Some("ship feature".into()),
                cwd: Some("/m/work/t1".into()),
                command: Some("git push origin HEAD:main".into()),
                evidence: false,
            },
            RoleAction::AskPrompt {
                role: "actor-t1-c1".into(),
                advise: ApprovalDecision::Allow,
                why: "the delivery stays inside the task worktree".into(),
            },
            RoleAction::AskRemote {
                hosts: vec!["host-a".into(), "host-b".into()],
                why: Some("check logs".into()),
            },
            RoleAction::TaskNew {
                title: "add feature".into(),
                task_kind: "feature".into(),
                acceptance: body("accept"),
                depends_on: vec!["t0".into()],
                supervised: true,
            },
            RoleAction::TaskSupervise { task: "t1".into() },
            RoleAction::Verdict {
                task: Some("t2".into()),
                verdict: crate::supervise::AuditVerdict::ChangesRequested,
                report: RoleBody::unnamed("verdict body"),
                findings: Some(body("findings.json")),
                follow_ups: None,
                usage: None,
            },
            RoleAction::Dispute {
                task: Some("t1".into()),
                reason: "edge case handled".into(),
            },
        ];
        for action in actions {
            let env = RoleEnvelope::new("req-1", 5, &action).unwrap();
            assert_eq!(env.parse_action().unwrap(), action, "{action:?}");
        }
    }

    #[test]
    fn a_body_name_must_be_a_bare_leaf() {
        for good in ["report.md", "acme-v2-plan.md", "f", "a b.txt", "x_1-2.md"] {
            assert!(valid_body_name(good), "{good:?} should be valid");
        }
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "..\\x",
            "../x",
            "a\\b",
            "bad\nname",
            "nul\u{0}byte",
            ".hidden",
        ] {
            assert!(!valid_body_name(bad), "{bad:?} should be refused");
        }
        assert!(!valid_body_name(&"x".repeat(MAX_BODY_NAME_CHARS + 1)));
        assert!(valid_body_name(&"x".repeat(MAX_BODY_NAME_CHARS)));
    }

    #[test]
    fn a_named_body_carries_its_name_and_an_unnamed_one_does_not() {
        let named = RoleBody::named("body", "acme-v2-plan.md");
        assert_eq!(named.name(), Some("acme-v2-plan.md"));
        assert_eq!(named.text(), "body");
        let unnamed = RoleBody::unnamed("typed");
        assert_eq!(unnamed.name(), None);
        assert_eq!(unnamed.text(), "typed");
    }

    #[test]
    fn the_read_actions_are_reads() {
        assert!(
            RoleAction::DesignShow {
                version: None,
                round: None,
                json: false,
            }
            .is_read()
        );
        assert!(
            RoleAction::ReportShow {
                file: "reports/x.md".into(),
            }
            .is_read()
        );
        assert!(
            !RoleAction::DesignOpen {
                req: None,
                suggest_skip: false,
                reason: None,
            }
            .is_read()
        );
    }

    #[test]
    fn key_derivation_is_deterministic_and_domain_separated_from_rid() {
        let token = "0123456789abcdef0123456789abcdef";
        let k1 = role_key(token);
        let k2 = role_key(token);
        assert_eq!(k1, k2);
        let k_hex = role_key_hex(token);
        assert_eq!(k_hex.len(), 64);
        assert_eq!(parse_hex_32(&k_hex), Some(k1));
        assert_ne!(k_hex, crate::hollywood::sha256_hex(token.as_bytes()));
        assert_ne!(role_key("other-token"), k1);
        assert_eq!(parse_hex_32("short"), None);
        assert_eq!(parse_hex_32(&"G".repeat(64)), None);
    }

    #[test]
    fn canonical_json_sorts_object_keys_and_mac_input_is_length_delimited() {
        let a: Value = serde_json::from_str(r#"{"z":1,"a":{"d":4,"b":2}}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a":{"b":2,"d":4},"z":1}"#).unwrap();
        assert_eq!(canonical_json_bytes(&a), canonical_json_bytes(&b));
        assert_eq!(
            String::from_utf8(canonical_json_bytes(&a)).unwrap(),
            r#"{"a":{"b":2,"d":4},"z":1}"#
        );
        // Field boundaries cannot collide across adjacent strings.
        assert_ne!(
            canonical_mac_input("ab", 5, "c", &a),
            canonical_mac_input("a", 5, "bc", &a)
        );
    }

    #[test]
    fn signed_envelope_verifies_and_rejects_tamper_wrong_key_wrong_rid_and_missing_mac() {
        let token = "0123456789abcdef0123456789abcdef";
        let rid = role_rid(token);
        let key = role_key(token);
        let action = RoleAction::Progress {
            text: "step one".into(),
            progress_kind: Default::default(),
        };

        let env = RoleEnvelope::signed("req-1", 1000, &rid, &key, &action).unwrap();
        assert!(env.mac.is_some());
        assert!(env.verify_mac(&key, &rid));

        // Wrong key or another role's token fails.
        let other_key = role_key("fedcba9876543210fedcba9876543210");
        assert!(!env.verify_mac(&other_key, &rid));

        // Wrong rid fails.
        assert!(!env.verify_mac(&key, "000000000000"));

        // Tampered action fails.
        let mut tampered_action = env.clone();
        tampered_action.action = serde_json::json!({ "kind": "progress", "text": "tampered" });
        assert!(!tampered_action.verify_mac(&key, &rid));

        // Tampered req_id or ts_ms fails.
        let mut tampered_id = env.clone();
        tampered_id.req_id = "req-2".into();
        assert!(!tampered_id.verify_mac(&key, &rid));

        let mut tampered_ts = env.clone();
        tampered_ts.ts_ms = 1001;
        assert!(!tampered_ts.verify_mac(&key, &rid));

        // Unsigned or malformed MAC fails.
        let unsigned = RoleEnvelope::new("req-1", 1000, &action).unwrap();
        assert!(!unsigned.verify_mac(&key, &rid));

        let mut bad_hex = env.clone();
        bad_hex.mac = Some("not-hex".into());
        assert!(!bad_hex.verify_mac(&key, &rid));
    }
}
