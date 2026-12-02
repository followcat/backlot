//! Environment construction for `backlot check-run`: the same stripped
//! passthrough as delivery checks, with any role guard shim directories
//! removed from `PATH` before the person-declared command starts.

use std::collections::BTreeMap;

use crate::checks;
use crate::guard_prep::strip_shim_dirs;

/// Build the environment for a manually invoked declared check.
///
/// This intentionally starts from [`checks::env_for`] so `BACKLOT_*`,
/// `HC_*`, secrets, and undeclared variables behave exactly as they do
/// for delivery checks. Role `GIT_CONFIG_*` hook entries need no extra
/// removal here: they are outside that passthrough, and the numbered
/// `GIT_CONFIG_KEY_<n>` names needed to carry them are refused in
/// `check_env` as credential-shaped. Only the PATH shim half of the role
/// guard can otherwise leak into a manually invoked check, so strip it.
pub(crate) fn env_for_check_run(
    stage_env: &BTreeMap<String, String>,
    check_env: &[String],
) -> Vec<(String, String)> {
    checks::env_for(stage_env, check_env)
        .into_iter()
        .map(|(name, value)| {
            if name == "PATH" {
                (name, strip_shim_dirs(&value, None))
            } else {
                (name, value)
            }
        })
        .collect()
}
