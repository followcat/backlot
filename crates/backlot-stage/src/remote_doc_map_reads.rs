//! Read-only viewer command mapping for server execution.

use std::path::Path;

use backlot_model::req_wire::ReqAction;

use crate::args::Common;
use crate::cli::{Env, Fail};

use super::{MappedCmd, with_studio};

pub(super) fn hollywood_show(seq: u64) -> MappedCmd {
    MappedCmd::Action(ReqAction::HollywoodShow { seq })
}

pub(super) fn report_show(common: &Common, env: &Env, file: &Path) -> Result<MappedCmd, Fail> {
    let file = file
        .to_str()
        .ok_or_else(|| Fail::usage("--file must be valid UTF-8 for server transport"))?
        .to_owned();
    Ok(with_studio(common, env, move |studio| {
        ReqAction::ReportShow { studio, file }
    }))
}

pub(super) fn records(
    common: &Common,
    env: &Env,
    json: bool,
    all: bool,
    kind: Option<&str>,
) -> MappedCmd {
    let studio = if all {
        None
    } else {
        common
            .studio
            .clone()
            .or_else(|| env.get("BACKLOT_STUDIO").map(str::to_owned))
    };
    MappedCmd::Action(ReqAction::Records {
        studio,
        json,
        all,
        kind: kind.map(str::to_owned),
    })
}
