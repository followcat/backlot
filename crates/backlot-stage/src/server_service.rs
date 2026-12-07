//! `backlot server service [--print | --write] [--session <s>]`:
//! systemd `--user` unit `backlot-server.service` (or `backlot-server-<s>.service`).

use crate::args::Common;
use crate::cli::{Env, Fail};
use crate::server_lock::DEFAULT_SESSION;
use crate::service;

const DEFAULT_UNIT: &str = "backlot-server.service";

/// Generate or install the systemd `--user` unit for `backlot server run`.
pub(crate) fn run(common: &Common, env: &Env, write: bool) -> Result<String, Fail> {
    let session = common.session.as_deref().unwrap_or(DEFAULT_SESSION);
    let unit = unit_name(session)?;
    let exe = std::env::current_exe()
        .map_err(|e| Fail::refused(format!("current_exe: {e}")))?
        .to_string_lossy()
        .into_owned();
    let exec_start = format!(
        "{} server run --session {}",
        service::quote(&exe),
        service::quote(session)
    );
    let desc = if session == DEFAULT_SESSION {
        "backlot single server".to_string()
    } else {
        format!("backlot single server (hc session {session})")
    };
    let path_env = build_service_path(std::path::Path::new(&exe), env.get("HOME"));
    let exec_start_pre = format!(
        "/usr/bin/env HC_SESSION={} hc server start",
        service::quote(session)
    );
    let extra_env = [("PATH", path_env.as_str())];
    let text = service::render_unit(
        &desc,
        env.get("BACKLOT_STATE_DIR"),
        &exec_start,
        "always",
        2,
        service::ServiceExtras {
            env: &extra_env,
            exec_start_pre: Some(&exec_start_pre),
            kill_mode: Some("process"),
        },
    );
    if !write {
        return Ok(text);
    }
    service::write_unit(env, &unit, &text)
}

fn unit_name(session: &str) -> Result<String, Fail> {
    service::validate_session_name(session)?;
    if session == DEFAULT_SESSION {
        Ok(DEFAULT_UNIT.to_string())
    } else {
        Ok(format!("backlot-server-{session}.service"))
    }
}

/// Build the deduplicated `PATH` string for `backlot-server.service`.
pub(crate) fn build_service_path(exe: &std::path::Path, home: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut push = |dir: &str| {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && !parts.iter().any(|existing| existing == trimmed) {
            parts.push(trimmed.to_owned());
        }
    };
    if let Some(dir) = exe.parent().and_then(|p| p.to_str()) {
        push(dir);
    }
    if let Some(h) = home
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty())
    {
        push(&format!("{h}/.local/bin"));
    }
    for fixed in ["/usr/local/bin", "/usr/bin", "/bin"] {
        push(fixed);
    }
    parts.join(":")
}
