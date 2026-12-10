//! `pi`-specific permission gating on OSC 7501 status and panel
//! recognition, isolating `Stage::permission` fallback logic.

use hc_proto::terminal::Status;

use crate::permit_cmd::{Target, target_from_tool_input};
use crate::runners::{self, work, work_pi};
use crate::signals::Signal;

fn status_allows_permission(status: Option<&Status>) -> bool {
    match status {
        None => true,
        Some(s) => s.state == "blocked" && s.kind.as_deref() == Some("permission"),
    }
}

/// Whether `runner` is allowed to enter or act on a permission episode.
pub(crate) fn episode_ready(runner: &str, status: Option<&Status>, screen: &str) -> bool {
    if runner != "pi" {
        return true;
    }
    status_allows_permission(status) && work::recognized_permission("pi", screen)
}

/// Target extraction for auto-answer grants: hook `tool_input` first,
/// falling back for `pi` only to a gated live screen panel with `→ Yes`.
pub(crate) fn auto_target(
    runner: &str,
    status: Option<&Status>,
    screen: &str,
    request: Option<&Signal>,
) -> Option<Target> {
    if let Some(target) = request
        .and_then(|s| s.tool_input.as_ref())
        .and_then(target_from_tool_input)
    {
        return Some(target);
    }
    if runner != "pi" || !episode_ready(runner, status, screen) || !work_pi::yes_selected(screen) {
        return None;
    }
    runners::prompt_detail("pi", screen).map(Target::Shell)
}
