//! B4 slice 5: a machine role's ledger verbs through its own document pair.
//!
//! When `BACKLOT_ROLE_TOKEN` is set the role runs on a machine whose core
//! has no ledger. Its `backlot` builds the same request the verb would
//! execute locally, CAS-appends it to `bl.r.<rid>` on the **local** core
//! (the machine's own, pinned by `HC_SESSION`/`HC_SOCKET`), waits for the
//! matching answer in `bl.a.<rid>`, and prints whatever the hub answered.
//! It never appends to a ledger it does not have and never pretends success:
//! a timeout returns exit `75` (`Fail::Unavailable`) stating that the hub is
//! unreachable and the action will be recorded when the line returns.
//!
//! Only ledger verbs reach here; person-only verbs are refused before this
//! branch exactly as on the hub. Bodies travel as text inside the request.

use std::fmt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use backlot_model::role_wire::{
    MAX_ROLE_ACKS, MAX_ROLE_BODY_BYTES, MAX_ROLE_QUEUE, ROLE_DOC_MAX_BYTES, ROLE_REQ_SCHEMA,
    RoleAck, RoleAckDoc, RoleAction, RoleEnvelope, RoleReqDoc, role_ack_doc, role_key,
    role_req_doc, role_rid, valid_rid,
};
use hc_proto::client::{CallError, Client};
use hc_proto::doc::{DocGetParams, DocSetParams};
use hc_proto::jsonrpc::error_kind;

use crate::cli::Fail;

const MAX_CAS_ATTEMPTS: usize = 3;
/// At most one body is capped at this many bytes.
pub const MAX_BODY: usize = MAX_ROLE_BODY_BYTES;
/// The role waits this long for the hub to answer one request.
pub const DEFAULT_WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(50);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One role's document pair on `client` — the machine's own core — holding
/// only the derived `rid` and signing key `k` from `BACKLOT_ROLE_TOKEN`.
pub struct RoleLink {
    pub rid: String,
    key: [u8; 32],
    pub client: Client,
}

impl fmt::Debug for RoleLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoleLink")
            .field("rid", &self.rid)
            .field("key", &"[redacted]")
            .finish()
    }
}

impl RoleLink {
    /// Derive `<rid>` and signing key `k` from `BACKLOT_ROLE_TOKEN`.
    pub fn new(token: &str, client: Client) -> Result<Self, Fail> {
        if token.trim().is_empty() {
            return Err(Fail::refused("no role token"));
        }
        let rid = role_rid(token);
        if !valid_rid(&rid) {
            return Err(Fail::refused("the role token does not derive a usable id"));
        }
        let key = role_key(token);
        Ok(RoleLink { rid, key, client })
    }

    /// Build a signed request envelope bound to this role's `rid` and `k`.
    pub fn sign(
        &self,
        req_id: impl Into<String>,
        ts_ms: u64,
        action: &RoleAction,
    ) -> Result<RoleEnvelope, Fail> {
        RoleEnvelope::signed(req_id, ts_ms, &self.rid, &self.key, action)
            .map_err(|e| Fail::refused(format!("request encode: {e}")))
    }

    /// Refuse a body over the 256 KiB cap before anything is read or posted.
    pub fn check_body(flag: &str, body: &str) -> Result<(), Fail> {
        let n = body.len();
        if n > MAX_BODY {
            return Err(Fail::refused(format!(
                "{flag} body is {n} bytes; the most the hub takes in one request is {MAX_BODY} — split it"
            )));
        }
        Ok(())
    }

    /// Send one request and wait for its answer. On timeout the line is
    /// down as far as the role can tell, and the failure says so.
    pub async fn request(
        &self,
        envelope: &RoleEnvelope,
        timeout: Duration,
    ) -> Result<RoleAck, Fail> {
        self.append(envelope).await?;
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(ack) = self.find_ack(&envelope.req_id).await? {
                return Ok(ack);
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return Err(Fail::unavailable(
                    "hub unreachable; the action will be recorded when the line returns",
                ));
            };
            tokio::time::sleep(rem.min(POLL)).await;
        }
    }

    pub(crate) async fn append(&self, envelope: &RoleEnvelope) -> Result<(), Fail> {
        let name = role_req_doc(&self.rid);
        let env_val = serde_json::to_value(envelope)
            .map_err(|e| Fail::refused(format!("request does not serialize: {e}")))?;
        for attempt in 0..MAX_CAS_ATTEMPTS {
            let got = self
                .client
                .doc_get(DocGetParams {
                    name: name.clone(),
                    on: None,
                })
                .await
                .map_err(Fail::call)?;
            let mut doc = if got.value.is_null() {
                RoleReqDoc::default()
            } else {
                serde_json::from_value::<RoleReqDoc>(got.value.clone())
                    .map_err(|e| Fail::refused(format!("malformed {name}: {e}")))?
            };
            if doc.queue.len() >= MAX_ROLE_QUEUE {
                return Err(Fail::refused("the hub is behind; try again shortly"));
            }
            doc.schema = ROLE_REQ_SCHEMA.into();
            doc.queue.push(env_val.clone());
            let value = serde_json::to_value(&doc)
                .map_err(|e| Fail::refused(format!("request queue does not serialize: {e}")))?;
            // The core caps a document at 1 MiB; a body near the cap can fill
            // it with a few requests. Refuse before the write rather than let
            // `doc.set` fail on size.
            if serde_json::to_vec(&value).map(|b| b.len()).unwrap_or(0) > ROLE_DOC_MAX_BYTES {
                return Err(Fail::refused(
                    "the hub is behind and the request document is full; try again once it drains",
                ));
            }
            match self
                .client
                .doc_set(DocSetParams {
                    name: name.clone(),
                    on: None,
                    value,
                    version: got.version,
                })
                .await
            {
                Ok(_) => return Ok(()),
                Err(CallError::Rpc(err))
                    if err.is_kind(error_kind::CONFLICT) && attempt + 1 < MAX_CAS_ATTEMPTS =>
                {
                    continue;
                }
                Err(CallError::Rpc(err)) if err.is_kind(error_kind::CONFLICT) => {
                    return Err(Fail::refused("the hub is behind; try again shortly"));
                }
                Err(e) => return Err(Fail::call(e)),
            }
        }
        Err(Fail::refused("the hub is behind; try again shortly"))
    }

    async fn find_ack(&self, req_id: &str) -> Result<Option<RoleAck>, Fail> {
        let name = role_ack_doc(&self.rid);
        let got = self
            .client
            .doc_get(DocGetParams {
                name: name.clone(),
                on: None,
            })
            .await
            .map_err(Fail::call)?;
        if got.value.is_null() {
            return Ok(None);
        }
        let doc = serde_json::from_value::<RoleAckDoc>(got.value)
            .map_err(|e| Fail::refused(format!("malformed {name}: {e}")))?;
        Ok(doc.acks.into_iter().find(|a| a.req_id == req_id))
    }
}

/// The text an answer carries, or its refusal line.
pub fn ack_text(ack: RoleAck) -> Result<String, Fail> {
    if ack.ok {
        Ok(ack.text().unwrap_or_default().to_string())
    } else {
        Err(Fail::refused(
            ack.error.unwrap_or_else(|| "request failed".into()),
        ))
    }
}

/// Trim an answer document to the size and count bounds the core allows,
/// keeping the newest acks — the same rule `plugin.backlot.res` uses.
pub fn trim_acks(doc: &mut RoleAckDoc) {
    if doc.acks.len() > MAX_ROLE_ACKS {
        let drop_n = doc.acks.len() - MAX_ROLE_ACKS;
        doc.acks.drain(0..drop_n);
    }
    let budget = ROLE_DOC_MAX_BYTES / 2;
    while doc.acks.len() > 1 {
        let size = serde_json::to_vec(doc)
            .map(|b| b.len())
            .unwrap_or(usize::MAX);
        if size <= budget {
            break;
        }
        doc.acks.remove(0);
    }
}

/// A fresh request id, unique enough for one role's queue.
pub fn new_req_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("role-{}-{}-{seq}", now_ms(), std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_over_the_cap_is_refused_before_anything_is_read() {
        let big = "x".repeat(MAX_BODY + 1);
        let err = RoleLink::check_body("--report", &big).unwrap_err();
        assert!(
            err.message().contains(&MAX_BODY.to_string()),
            "{}",
            err.message()
        );
        let ok = "x".repeat(MAX_BODY);
        assert!(RoleLink::check_body("--report", &ok).is_ok());
    }

    #[test]
    fn trims_keep_the_newest_acks() {
        let mut doc = RoleAckDoc::default();
        for i in 0..(MAX_ROLE_ACKS + 10) {
            doc.acks
                .push(RoleAck::ok_text(format!("r{i}"), i as u64, "ok"));
        }
        trim_acks(&mut doc);
        assert_eq!(doc.acks.len(), MAX_ROLE_ACKS);
        assert_eq!(
            doc.acks.last().unwrap().req_id,
            format!("r{}", MAX_ROLE_ACKS + 9)
        );
    }

    #[tokio::test]
    async fn role_link_rejects_empty_token_and_redacts_key_in_debug() {
        let dir = crate::test_support::TestDir::new("backlot-role-client-link");
        let core = crate::server_fake_core::FakeHcCore::spawn(dir.join("hc.sock"), "core-a");
        let ep = crate::role_docs_tests::endpoint(&core);
        let client = Client::connect(&ep, None).await.unwrap();
        let err = RoleLink::new("  ", client.clone()).unwrap_err();
        assert!(err.message().contains("no role token"));

        let token = "0123456789abcdef0123456789abcdef";
        let link = RoleLink::new(token, client).unwrap();
        let k_hex = backlot_model::role_wire::role_key_hex(token);
        let dbg = format!("{link:?}");
        assert!(!dbg.contains(token));
        assert!(!dbg.contains(&k_hex));
        assert!(dbg.contains(&link.rid));
    }
}
