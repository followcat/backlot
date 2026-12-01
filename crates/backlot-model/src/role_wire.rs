//! Per-role document wire (B4 slice 5): a machine role appends its ledger
//! requests to `bl.r.<rid>` on its own core and reads the answers from
//! `bl.a.<rid>`; the hub stage drains the request and writes the ledger.
//!
//! The pair is the same request/result shape as `plugin.backlot.req` /
//! `plugin.backlot.res`, but per role: `<rid>` is the first twelve hex
//! characters of `sha256(token)`, the token living only in the role's
//! environment. The hub never sees the token, only the `<rid>`.
//!
//! Additive-only: an unknown action tag yields a single error answer ack,
//! never a wedged queue. Bodies (`--report`, `--file`, `--text`) travel as
//! text inside the envelope; one body is capped at [`MAX_ROLE_BODY_BYTES`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::event::{Check, Priority, TaskStateChange, Verdict};
use crate::usage::Usage;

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

/// `<rid>` for a role token: the first [`RID_LEN`] hex characters of
/// `sha256(token)`. The token never leaves the role; only this is stored.
pub fn role_rid(token: &str) -> String {
    let hex = crate::hollywood::sha256_hex(token.as_bytes());
    hex[..RID_LEN].to_string()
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
    /// answers one error ack instead of failing the whole queue.
    pub action: Value,
}

impl RoleEnvelope {
    pub fn new(
        req_id: impl Into<String>,
        ts_ms: u64,
        action: &RoleAction,
    ) -> Result<Self, serde_json::Error> {
        Ok(RoleEnvelope {
            req_id: req_id.into(),
            ts_ms,
            action: serde_json::to_value(action)?,
        })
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
        report: String,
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
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ask: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        note: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<u64>,
    },
    /// `ask --file <file>`.
    Ask { text: String },
    /// `block --reason <r>`.
    Block {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        reason: String,
    },
    /// `review --task <t> --delivery <n> --verdict <v> --conclusion <c>
    /// [--findings <json>] [--upstream-changes <json>]`.
    Review {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        delivery: u32,
        verdict: Verdict,
        conclusion: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        findings: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upstream_changes: Option<String>,
    },
    /// `finding --task <t> --delivery <n> --findings <json>`.
    Finding {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        delivery: u32,
        findings: String,
    },
    /// `task new --title <t> --kind <k> --acceptance-file <file>`.
    TaskNew {
        title: String,
        task_kind: String,
        acceptance: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        depends_on: Vec<String>,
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
    Report { node: String, text: String },
    /// `status [--json] [--all]` — a read answered by the hub verbatim.
    Status { json: bool, all: bool },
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
            report: "body".into(),
            checks: Vec::new(),
            usage: None,
        };
        let env = RoleEnvelope::new("req-1", 5, &action).unwrap();
        assert_eq!(env.parse_action().unwrap(), action);
    }
}
