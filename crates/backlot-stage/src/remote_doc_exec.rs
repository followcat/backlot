//! Sending one request (or a reviewed dry run plus its commit) and
//! formatting the ack (B1b).

use std::time::Duration;

use backlot_model::req_read::{MAX_PAGES, ReadPage};
use backlot_model::req_results::StudioPlan;
use backlot_model::req_wire::{ReadView, ReqAction};
use hc_proto::client::Client;
use hc_proto::endpoint::Endpoint;
use serde_json::Value;

use crate::cli::Fail;

use super::format_ack_json;

/// The same, choosing the command's `--json` document over its text.
/// A destructive commit first sends its own dry run and echoes the
/// returned confirm token, so one invocation behaves like the local
/// command.
pub(crate) async fn execute_client_with(
    client: &Client,
    endpoint: Option<&Endpoint>,
    action: &ReqAction,
    timeout: Duration,
    json: bool,
) -> Result<String, Fail> {
    execute_client_confirmed(client, endpoint, action, timeout, json, None).await
}

/// The same with a token a dialog already reviewed: a destructive
/// commit carrying it is sent as-is, so a stale plan is refused
/// instead of silently re-reviewed. `None` keeps the one-invocation
/// dry-run-then-commit flow.
pub async fn execute_client_confirmed(
    client: &Client,
    endpoint: Option<&Endpoint>,
    action: &ReqAction,
    timeout: Duration,
    json: bool,
    token: Option<String>,
) -> Result<String, Fail> {
    if let Some(token) = token
        && review_request(action).is_some()
    {
        let ack =
            crate::doc_client::send_request(client, endpoint, action, Some(token), timeout).await?;
        return format_ack_json(action, ack, json);
    }
    if let Some(dry) = review_request(action) {
        let ack = crate::doc_client::send_request(client, endpoint, &dry, None, timeout).await?;
        if !ack.ok {
            return format_ack_json(&dry, ack, json);
        }
        let token = plan_token(&ack)?;
        let ack =
            crate::doc_client::send_request(client, endpoint, action, Some(token), timeout).await?;
        return format_ack_json(action, ack, json);
    }
    if let ReqAction::Read { view, .. } = action {
        return read_view(client, endpoint, view, timeout).await;
    }
    let ack = crate::doc_client::send_request(client, endpoint, action, None, timeout).await?;
    format_ack_json(action, ack, json)
}

/// A `read` view in full: page after page from offset 0, starting over
/// (at most three times) when the view changes between pages.
async fn read_view(
    client: &Client,
    endpoint: Option<&Endpoint>,
    view: &ReadView,
    timeout: Duration,
) -> Result<String, Fail> {
    for _ in 0..4 {
        let mut text = String::new();
        let mut tag: Option<String> = None;
        let mut changed = false;
        for _ in 0..MAX_PAGES {
            let action = ReqAction::Read {
                view: view.clone(),
                offset: text.len() as u64,
            };
            let ack =
                crate::doc_client::send_request(client, endpoint, &action, None, timeout).await?;
            if !ack.ok {
                return format_ack_json(&action, ack, false);
            }
            let page: ReadPage = serde_json::from_value(ack.result.unwrap_or_default())
                .map_err(|e| Fail::core(format!("malformed server page: {e}")))?;
            if tag.as_ref().is_some_and(|t| *t != page.etag) {
                changed = true;
                break;
            }
            tag = Some(page.etag);
            text.push_str(&page.text);
            if text.len() as u64 >= page.total {
                return Ok(text);
            }
            if page.text.is_empty() {
                return Err(Fail::core("server sent an empty page"));
            }
        }
        if !changed {
            return Err(Fail::core(format!(
                "the view is longer than {MAX_PAGES} pages"
            )));
        }
    }
    Err(Fail::core(
        "the view kept changing while it was read; try again",
    ))
}

/// A dry run's two answers: the text/JSON the local command prints and
/// the confirm token its commit must echo. The dialogs show the text
/// and keep the token.
pub async fn execute_plan(
    client: &Client,
    endpoint: Option<&Endpoint>,
    action: &ReqAction,
    timeout: Duration,
    json: bool,
) -> Result<(String, String), Fail> {
    let ack = crate::doc_client::send_request(client, endpoint, action, None, timeout).await?;
    if !ack.ok {
        let Err(e) = format_ack_json(action, ack, json) else {
            unreachable!("a refused ack always formats to an error")
        };
        return Err(e);
    }
    let token = plan_token(&ack)?;
    let text = format_ack_json(action, ack, json)?;
    Ok((text, token))
}

/// A commit that must be reviewed: its own dry run, carried out in the
/// same invocation.
fn review_request(action: &ReqAction) -> Option<ReqAction> {
    match action {
        ReqAction::StudioDelete {
            studio,
            dry_run: false,
            force,
        } => Some(ReqAction::StudioDelete {
            studio: studio.clone(),
            dry_run: true,
            force: *force,
        }),
        ReqAction::StudioPrune {
            studio,
            all_finished,
            dry_run: false,
            force,
        } => Some(ReqAction::StudioPrune {
            studio: studio.clone(),
            all_finished: *all_finished,
            dry_run: true,
            force: *force,
        }),
        ReqAction::StudioRestore {
            archived,
            name,
            dry_run: false,
        } => Some(ReqAction::StudioRestore {
            archived: archived.clone(),
            name: name.clone(),
            dry_run: true,
        }),
        _ => None,
    }
}

fn plan_token(ack: &backlot_model::req_wire::ResAck) -> Result<String, Fail> {
    let val = ack
        .result
        .clone()
        .ok_or_else(|| Fail::core("server ack omitted result payload"))?;
    let plan: StudioPlan<Value> = serde_json::from_value(val)
        .map_err(|e| Fail::core(format!("malformed server plan: {e}")))?;
    Ok(plan.confirm_token)
}
