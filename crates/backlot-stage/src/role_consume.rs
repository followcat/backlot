//! B4 slice 5 + slice 6: the hub's consumer for the role document pair.
//!
//! The stage reads each active issued role's `bl.r.<rid>` on the machine,
//! verifies its envelope MAC in constant time under the stored key `k` before
//! parsing or executing the action, runs each valid request through the same
//! code path the local verb uses — as that role, with the identity from the
//! rid record, `via: "doc"` — and writes the answer to `bl.a.<rid>`. A
//! duplicate request id is answered again from the stored ack without
//! re-execution; an expired one is refused (`validate_timestamp`); unknown or
//! retired rids (including pre-slice-6 records without `k`) are not walked
//! and leave no side effects.
//!
//! How the request is read: the stage calls `doc.get{on: <machine>}` for the
//! rid's document once per tick, at most one read per role per tick. The
//! mirrored `events.subscribe` doc event could wake it sooner, but the event
//! carries no value and no writer, and the value must be re-fetched with
//! `doc.get{on}` anyway — so the tick poll is the one read, and the wake is
//! the stage's ordinary one-second cadence.

use std::collections::HashSet;
use std::path::Path;

use backlot_model::role_wire::{
    MAX_ROLE_QUEUE, ROLE_ACK_SCHEMA, ROLE_REQ_SCHEMA, RoleAck, RoleAckDoc, RoleEnvelope,
    RoleReqDoc, role_ack_doc, role_req_doc,
};
use hc_proto::client::CallError;
use hc_proto::doc::{DocGetParams, DocSetParams};
use hc_proto::jsonrpc::error_kind;
use serde_json::Value;

use crate::cli::{Caller, Env, Fail};
use crate::daemon::Stage;
use crate::role_docs::{RoleDocRecord, RoleDocs};
use crate::role_exec::execute_action;

const MAX_CAS_ATTEMPTS: usize = 8;
/// Uniform refusal message for a missing or invalid request MAC — never leaks
/// whether the rid exists or which part of verification failed.
pub(crate) const AUTH_REFUSED: &str = "request authentication failed";

/// Drain every issued role's request document for one studio, once. Returns
/// how many requests were executed (so the summary can be refreshed).
pub async fn drain_studio(
    stage: &Stage,
    docs: &mut RoleDocs,
    dir: &Path,
    studio: &str,
    now_ms: u64,
) -> Result<usize, Fail> {
    let records = docs.records(studio);
    let mut handled = 0;
    for record in records {
        handled += drain_one(stage, docs, dir, studio, &record, now_ms).await?;
    }
    Ok(handled)
}

/// One role's request document: read, execute unhandled entries as that
/// role, answer, and CAS-drain handled ones.
async fn drain_one(
    stage: &Stage,
    docs: &mut RoleDocs,
    dir: &Path,
    studio: &str,
    record: &RoleDocRecord,
    now_ms: u64,
) -> Result<usize, Fail> {
    let rid = match docs.rid_of(record) {
        Some(rid) => rid.to_string(),
        None => return Ok(0),
    };
    let Some(key) = record.verification_key() else {
        // A rid record without a valid `k` (from before slice 6) is retired.
        return Ok(0);
    };
    let machine = match stage.studio_machine(studio) {
        Some(m) => m,
        None => return Ok(0),
    };
    let req_name = role_req_doc(&rid);
    let got_res = stage
        .client
        .doc_get(DocGetParams {
            name: req_name.clone(),
            on: Some(machine.clone()),
        })
        .await;
    stage.observe_machine_call(Some(&machine), &got_res, now_ms);
    let got = got_res.map_err(Fail::call)?;
    if got.value.is_null() {
        return Ok(0);
    }

    let entries = extract_queue(&got.value);
    if entries.is_empty() {
        return Ok(0);
    }

    let env = Env {
        vars: stage.env_vars.clone(),
    };
    let mut new_acks: Vec<RoleAck> = Vec::new();
    let mut handled_ids: HashSet<String> = HashSet::new();
    let mut handled_corrupt: Vec<Value> = Vec::new();
    let mut executed = 0;

    for (idx, raw) in entries.iter().enumerate() {
        let envelope = match serde_json::from_value::<RoleEnvelope>(raw.clone()) {
            Ok(e) if !e.req_id.trim().is_empty() => e,
            _ => {
                if let Some(req_id) = raw.get("req_id").and_then(Value::as_str)
                    && !req_id.trim().is_empty()
                    && docs.cached_ack(&rid, req_id).is_none()
                {
                    new_acks.push(RoleAck::err(req_id, now_ms, "malformed request envelope"));
                }
                handled_corrupt.push(raw.clone());
                continue;
            }
        };

        // Verify the MAC in constant time BEFORE checking replay, parsing
        // the action, or executing anything. A bad or missing MAC is refused
        // with a uniform ack error, never appended, and never recorded in the
        // handled-id cache (so untrusted writes cannot evict legitimate ids).
        if !envelope.verify_mac(&key, &rid) {
            new_acks.push(RoleAck::err(&envelope.req_id, now_ms, AUTH_REFUSED));
            handled_corrupt.push(raw.clone());
            continue;
        }

        handled_ids.insert(envelope.req_id.clone());

        if let Some(prev) = docs.cached_ack(&rid, &envelope.req_id) {
            new_acks.push(prev);
            continue;
        }

        let ack = if idx >= MAX_ROLE_QUEUE {
            RoleAck::err(&envelope.req_id, now_ms, "the hub is behind")
        } else if let Err(msg) =
            stage.validate_role_timestamp(Some(&machine), envelope.ts_ms, now_ms)
        {
            RoleAck::err(&envelope.req_id, now_ms, msg)
        } else {
            match envelope.parse_action() {
                Ok(action) => {
                    match execute_action(stage, &env, dir, studio, &record.role, action, now_ms)
                        .await
                    {
                        Ok(text) => {
                            executed += 1;
                            RoleAck::ok_text(&envelope.req_id, now_ms, text)
                        }
                        Err(e) => RoleAck::err(&envelope.req_id, now_ms, e.message()),
                    }
                }
                Err(msg) => RoleAck::err(&envelope.req_id, now_ms, msg),
            }
        };

        docs.remember(&rid, ack.clone());
        new_acks.push(ack);
    }

    if !new_acks.is_empty() {
        write_acks(stage, &machine, &rid, new_acks).await?;
    }
    drain_handled(
        stage,
        &machine,
        &rid,
        got.version,
        &entries,
        &handled_ids,
        &handled_corrupt,
    )
    .await?;
    Ok(executed)
}

fn extract_queue(value: &Value) -> Vec<Value> {
    value
        .get("queue")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

async fn write_acks(
    stage: &Stage,
    machine: &str,
    rid: &str,
    new_acks: Vec<RoleAck>,
) -> Result<(), Fail> {
    let name = role_ack_doc(rid);
    for _ in 0..MAX_CAS_ATTEMPTS {
        let got = stage
            .client
            .doc_get(DocGetParams {
                name: name.clone(),
                on: Some(machine.to_string()),
            })
            .await
            .map_err(Fail::call)?;
        let mut doc = if got.value.is_null() {
            RoleAckDoc::default()
        } else {
            serde_json::from_value::<RoleAckDoc>(got.value.clone()).unwrap_or_default()
        };
        doc.schema = ROLE_ACK_SCHEMA.into();
        for ack in &new_acks {
            if !doc.acks.iter().any(|e| e.req_id == ack.req_id) {
                doc.acks.push(ack.clone());
            }
        }
        crate::role_client::trim_acks(&mut doc);
        let value =
            serde_json::to_value(&doc).map_err(|e| Fail::refused(format!("ack encode: {e}")))?;
        match stage
            .client
            .doc_set(DocSetParams {
                name: name.clone(),
                on: Some(machine.to_string()),
                value,
                version: got.version,
            })
            .await
        {
            Ok(_) => return Ok(()),
            Err(CallError::Rpc(err)) if err.is_kind(error_kind::CONFLICT) => continue,
            Err(e) => return Err(Fail::call(e)),
        }
    }
    Err(Fail::refused("conflict writing the role answer document"))
}

#[allow(clippy::too_many_arguments)]
async fn drain_handled(
    stage: &Stage,
    machine: &str,
    rid: &str,
    initial_version: u64,
    initial_entries: &[Value],
    handled_ids: &HashSet<String>,
    handled_corrupt: &[Value],
) -> Result<(), Fail> {
    let name = role_req_doc(rid);
    let mut version = initial_version;
    let mut current_entries = initial_entries.to_vec();

    for attempt in 0..MAX_CAS_ATTEMPTS {
        let mut corrupt_rem = handled_corrupt.to_vec();
        let remaining: Vec<Value> = current_entries
            .into_iter()
            .filter(|raw| {
                if let Some(id) = raw.get("req_id").and_then(Value::as_str)
                    && handled_ids.contains(id)
                {
                    return false;
                }
                if let Some(pos) = corrupt_rem.iter().position(|c| c == raw) {
                    corrupt_rem.remove(pos);
                    return false;
                }
                true
            })
            .collect();

        let next = RoleReqDoc {
            schema: ROLE_REQ_SCHEMA.into(),
            queue: remaining,
        };
        let value =
            serde_json::to_value(&next).map_err(|e| Fail::refused(format!("drain encode: {e}")))?;
        match stage
            .client
            .doc_set(DocSetParams {
                name: name.clone(),
                on: Some(machine.to_string()),
                value,
                version,
            })
            .await
        {
            Ok(_) => return Ok(()),
            Err(CallError::Rpc(err))
                if err.is_kind(error_kind::CONFLICT) && attempt + 1 < MAX_CAS_ATTEMPTS =>
            {
                let got = stage
                    .client
                    .doc_get(DocGetParams {
                        name: name.clone(),
                        on: Some(machine.to_string()),
                    })
                    .await
                    .map_err(Fail::call)?;
                version = got.version;
                current_entries = extract_queue(&got.value);
            }
            Err(e) => return Err(Fail::call(e)),
        }
    }
    Err(Fail::refused("conflict draining the role request document"))
}

/// The role caller identity a request runs under — always the role from the
/// rid record, never from the request body.
pub(crate) fn caller(studio: &str, role: &str) -> Caller {
    let mut c = Caller::doc_user(studio);
    c.role = role.to_string();
    c
}
