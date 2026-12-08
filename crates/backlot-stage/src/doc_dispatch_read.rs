//! The server's `read` views: the same read-only commands the CLI runs
//! locally (`hollywood show`, `report show`, `msg show`, `status`,
//! `records`, `studio list`), rendered on the hub and answered a page at a time so a
//! large status or design discussion fits the ack cap. Nothing is
//! appended to any ledger.

use std::path::Path;

use backlot_model::req_read;
use backlot_model::req_wire::ReadView;
use serde_json::Value;

use crate::args::{Cmd, Common};
use crate::cli::{self, Env, Fail};

/// One page of `view`, starting at byte `offset` of its full text.
pub(crate) fn read(base: &Path, env: &Env, view: &ReadView, offset: u64) -> Result<Value, Fail> {
    let full = render(base, env, view)?;
    let page = req_read::page(&full, offset).map_err(Fail::refused)?;
    serde_json::to_value(page).map_err(|e| Fail::refused(format!("result serialize: {e}")))
}

/// The view's full text — exactly what the local command prints.
fn render(base: &Path, env: &Env, view: &ReadView) -> Result<String, Fail> {
    match view {
        ReadView::HollywoodShow { seq } => crate::hwood_show::show_in(base, *seq),
        ReadView::ReportShow { studio, file } => {
            let common = person(studio)?;
            let mut out = Vec::new();
            crate::hwood_read::report_show(&common, env, base, Path::new(file), &mut out)?;
            Ok(String::from_utf8_lossy(&out).into_owned())
        }
        ReadView::MsgShow { studio, seq, json } => {
            crate::msg_show::show(&person(studio)?, env, base, *seq, *json)
        }
        ReadView::Status { studio, json, full } => local_read(
            studio,
            env,
            base,
            &Cmd::Status {
                json: *json,
                all: false,
                full: *full,
            },
        ),
        ReadView::Records { studio, json, kind } => local_read(
            studio,
            env,
            base,
            &Cmd::Records {
                json: *json,
                all: false,
                kind: kind.clone(),
            },
        ),
        ReadView::StudioList { json, archived } => {
            crate::studio_list::run_for_base(base, *json, *archived)
        }
    }
}

fn local_read(studio: &str, env: &Env, base: &Path, cmd: &Cmd) -> Result<String, Fail> {
    crate::hwood_read::read(&person(studio)?, cmd, env, base)
        .unwrap_or_else(|| Err(Fail::refused("not a read view")))
}

/// The person reading one studio, as the queue's other verbs record them.
fn person(studio: &str) -> Result<Common, Fail> {
    Ok(Common {
        studio: Some(cli::check_studio_name(studio)?),
        role: Some("user".into()),
        task: None,
        session: None,
        remote: None,
        server: None,
        via: Some("doc".into()),
    })
}
