//! `CardAction::RemoteAccess` proposal, execution, cancellation suppression,
//! and preview helpers.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use backlot_model::event::{EventKind, OutwardOutcome, PermitKind, PermitScope};
use backlot_model::hollywood::{Card, CardAction, CardBase, stale};
use backlot_model::permit::{remote_hosts_for, resolve_role_key};
use backlot_model::state::{OutwardRequestRecord, StudioState};

use crate::daemon::Stage;
use crate::hcard::Step;
use crate::hcard_outward_env::record_outward_completed;
use crate::store;

impl Stage {
    /// Handle one remote-access request (`role.refused` with `hosts` or `outward.requested` from `ask --remote`).
    pub(crate) fn propose_remote_request(
        &self,
        hdir: &Path,
        sdir: &Path,
        studio: &str,
        state: &StudioState,
        req: &OutwardRequestRecord,
    ) {
        if self
            .hstate
            .borrow()
            .has_remote_access_source(studio, req.seq)
            || state.has_outward_source_completed(req.seq)
        {
            return;
        }
        let Some(role_key) = resolve_role_key(state, &req.role) else {
            return;
        };
        if role_key == "hollywood" {
            return;
        }
        let granted = remote_hosts_for(state, &role_key);
        let missing: Vec<String> = req
            .hosts
            .iter()
            .filter(|h| !granted.contains(h.as_str()))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if missing.is_empty() {
            return;
        }
        if resolved_after(state, &role_key, &missing, req.seq) {
            return;
        }

        // Non-explicit refusal during a declined session repeats the decline without re-proposing.
        if !req.explicit
            && missing
                .iter()
                .all(|h| state.remote_host_declined_before(&req.role, &role_key, h, req.seq))
        {
            record_outward_completed(
                sdir,
                0,
                req.seq,
                OutwardOutcome::Denied,
                None,
                "declined by user".into(),
                None,
            );
            return;
        }

        if self
            .hstate
            .borrow()
            .has_open_remote_access_card(studio, &role_key, &missing)
        {
            return;
        }

        let action = CardAction::RemoteAccess {
            studio: studio.to_string(),
            role: role_key,
            hosts: missing.clone(),
            command: crate::guard_rules::cap_command(&req.command),
            source_seq: req.seq,
        };
        let why = req
            .why
            .clone()
            .filter(|w| !w.trim().is_empty())
            .unwrap_or_else(|| {
                format!(
                    "connection to {} requested by {}",
                    missing.join(", "),
                    req.role
                )
            });
        self.record_proposal_result(
            hdir,
            sdir,
            req,
            Ok((action, why, CardBase::MissingRemoteGrants)),
        );
    }

    /// Execute an applied `CardAction::RemoteAccess`: grant one `PermitKind::Remote`
    /// per ungranted host (`by: user`) and record `OutwardCompleted { outcome: Succeeded }`.
    pub(crate) fn remote_access_step(
        &self,
        sdir: &Path,
        card: &Card,
        sstate: Option<StudioState>,
    ) -> Step {
        let CardAction::RemoteAccess {
            studio,
            role: role_key,
            hosts,
            source_seq,
            ..
        } = &card.action
        else {
            return Step::Fail("not a remote-access card".into());
        };
        let Some(s) = sstate else {
            return Step::Fail(format!("no studio '{studio}'"));
        };
        if s.has_outward_completion(card.seq) {
            return Step::Done;
        }
        // Crash recovery: if all grants for this card's source_seq already landed,
        // complete the outward record without failing staleness.
        let granted = remote_hosts_for(&s, role_key);
        let needed: Vec<String> = hosts
            .iter()
            .filter(|h| !granted.contains(h.as_str()))
            .cloned()
            .collect();
        if needed.is_empty()
            && hosts.iter().all(|h| {
                s.permits.values().any(|p| {
                    p.kind == PermitKind::Remote
                        && p.from == *source_seq
                        && p.role.as_deref() == Some(role_key.as_str())
                        && &p.rule == h
                })
            })
        {
            record_outward_completed(
                sdir,
                card.seq,
                *source_seq,
                OutwardOutcome::Succeeded,
                Some(0),
                format!(
                    "approved connections to {} for {role_key}",
                    hosts.join(", ")
                ),
                None,
            );
            return Step::Done;
        }
        if let Some(reason) = stale(&card.action, &card.base, Some(&s)) {
            return Step::Stale(reason);
        }

        for host in &needed {
            let rkey = role_key.clone();
            let rule = host.clone();
            let from = *source_seq;
            if let Err(e) = store::append(sdir, move |_, seq| {
                Ok::<_, std::convert::Infallible>(store::Pending {
                    event: backlot_model::NewEvent::new(
                        backlot_model::EventBy::role("user"),
                        EventKind::PermitGranted {
                            id: format!("p{seq}"),
                            scope: PermitScope::Role,
                            role: Some(rkey),
                            permit_kind: PermitKind::Remote,
                            rule,
                            outward: true,
                            from,
                            runner: "stage".into(),
                        },
                    ),
                    files: Vec::new(),
                })
            }) {
                return Step::Fail(format!("permit.granted: {e:?}"));
            }
        }

        record_outward_completed(
            sdir,
            card.seq,
            *source_seq,
            OutwardOutcome::Succeeded,
            Some(0),
            format!(
                "approved connections to {} for {role_key}",
                hosts.join(", ")
            ),
            None,
        );
        Step::Done
    }
}

/// True if an `OutwardCompleted` event recorded strictly after `req_seq`
/// already resolved every host in `missing` for `role_key`.
fn resolved_after(state: &StudioState, role_key: &str, missing: &[String], req_seq: u64) -> bool {
    state
        .outward_completions
        .iter()
        .filter(|c| c.seq > req_seq)
        .any(|c| {
            state.outward_requests.iter().any(|r| {
                r.seq == c.source_seq
                    && backlot_model::permit::role_key(state, &r.role) == role_key
                    && missing.iter().all(|h| r.hosts.contains(h))
            })
        })
}

/// Append detailed preview lines for a `RemoteAccess` card in `backlot card show`.
pub(crate) fn append_remote_preview(out: &mut String, action: &CardAction) {
    let CardAction::RemoteAccess {
        studio,
        role,
        hosts,
        command,
        ..
    } = action
    else {
        return;
    };
    let _ = write!(
        out,
        "\nstudio: {studio}\nrole: {role}\nhosts: {}\ncommand: {}",
        hosts.join(", "),
        backlot_model::redact::redact_command(command),
    );
}
