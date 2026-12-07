//! Publish and expire the core `backlot-lease` document from `backlot server run`.

use std::time::Duration;

use backlot_model::lease_wire::{LEASE_DOC_NAME, LEASE_SCHEMA, ServerLeaseDoc};
use hc_proto::client::{CallError, Client};
use hc_proto::doc::{DocGetParams, DocSetParams};
use hc_proto::jsonrpc::error_kind;

use crate::server_lock::ServerLockGuard;

const MAX_CAS_ATTEMPTS: usize = 3;
const SHUTDOWN_EXPIRE_TIMEOUT: Duration = Duration::from_millis(500);

/// Tracks initial lease emission and publishes updates only on initial start or 5s lock renewal.
#[derive(Debug, Default)]
pub(crate) struct Publisher {
    initial_sent: bool,
}

impl Publisher {
    /// Publish `backlot-lease` on startup and whenever `refresh_if_due` renewed (`renewed == true`).
    pub(crate) async fn sync_if_due(
        &mut self,
        client: &Client,
        guard: &ServerLockGuard,
        renewed: bool,
    ) {
        if self.initial_sent && !renewed {
            return;
        }
        self.initial_sent = true;
        if let Err(err) = publish_lease(client, &doc_from_guard(guard, guard.ttl_ms())).await {
            crate::stagelog::stage_log!("lease doc publish failed: {err}");
        }
    }

    /// Best-effort clean shutdown write: publish `ttl_ms: 0` so watchers flip immediately.
    pub(crate) async fn expire(&self, client: &Client, guard: &ServerLockGuard) {
        if let Err(err) = publish_lease(client, &doc_from_guard(guard, 0)).await {
            crate::stagelog::stage_log!("lease doc expire failed: {err}");
        }
    }
}

fn doc_from_guard(guard: &ServerLockGuard, ttl_ms: u64) -> ServerLeaseDoc {
    ServerLeaseDoc {
        v: LEASE_SCHEMA,
        session: guard.session().to_owned(),
        pid: guard.pid(),
        renewed_ms: guard.renewed_ms(),
        ttl_ms,
    }
}

/// Write `ServerLeaseDoc` into core doc `backlot-lease` via CAS `doc.get` + `doc.set`.
pub(crate) async fn publish_lease(client: &Client, lease: &ServerLeaseDoc) -> Result<(), String> {
    let value =
        serde_json::to_value(lease).map_err(|e| format!("serialize {LEASE_DOC_NAME}: {e}"))?;
    for attempt in 0..MAX_CAS_ATTEMPTS {
        let got = client
            .doc_get(DocGetParams {
                name: LEASE_DOC_NAME.into(),
                on: None,
            })
            .await
            .map_err(|e| format!("doc.get {LEASE_DOC_NAME}: {e}"))?;
        match client
            .doc_set(DocSetParams {
                name: LEASE_DOC_NAME.into(),
                on: None,
                value: value.clone(),
                version: got.version,
            })
            .await
        {
            Ok(_) => return Ok(()),
            Err(CallError::Rpc(err))
                if err.is_kind(error_kind::CONFLICT) && attempt + 1 < MAX_CAS_ATTEMPTS => {}
            Err(e) => return Err(format!("doc.set {LEASE_DOC_NAME}: {e}")),
        }
    }
    Err(format!(
        "doc.set {LEASE_DOC_NAME}: conflict retries exhausted"
    ))
}

/// Best-effort expire local `server-lease.json` and core doc `backlot-lease` on shutdown signal.
pub(crate) async fn expire_on_shutdown(
    client: &Client,
    pub_: Option<&Publisher>,
    guard: Option<&mut ServerLockGuard>,
) {
    if let (Some(pub_), Some(guard)) = (pub_, guard) {
        guard.expire();
        let _ = tokio::time::timeout(SHUTDOWN_EXPIRE_TIMEOUT, pub_.expire(client, guard)).await;
    }
}

#[cfg(test)]
#[path = "lease_doc_tests.rs"]
mod tests;
