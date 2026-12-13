//! Hub↔machine `backlot` version handshake and install stamps (B4 slice 8).
//!
//! One binary per machine lives at `<machine state>/backlot/remote/bin/backlot`
//! beside `<machine state>/backlot/remote/<studio>/`. Remote installation lives
//! in [`crate::machine_install`].

use std::path::{Path, PathBuf};

use hc_proto::client::{CallError, Client};
use hc_proto::exec::{ExecParams, ExecResult};

use crate::cli::Fail;
use crate::workareas::{self, state_dir_sh};

pub(crate) const HANDSHAKE_TIMEOUT_SECS: f64 = 10.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Handshake {
    Match {
        bin_path: String,
        version: String,
    },
    Missing {
        bin_path: String,
        expected: String,
    },
    Mismatch {
        bin_path: String,
        expected: String,
        found: String,
    },
    Unreachable {
        reason: String,
    },
}

/// Cached per-machine handshake outcome plus the install stamp observed when queried.
#[derive(Debug, Clone)]
pub(crate) struct CachedHandshake {
    pub outcome: Handshake,
    pub stamp: Option<String>,
}

/// Format the one-line user refusal or attention detail for `Missing` / `Mismatch`.
pub(crate) fn format_mismatch_line(
    machine: &str,
    handshake: &Handshake,
    with_add_install: bool,
) -> Option<String> {
    let fix = if with_add_install {
        format!("add --install, or run: backlot machine install {machine}")
    } else {
        format!("run: backlot machine install {machine}")
    };
    match handshake {
        Handshake::Mismatch {
            bin_path,
            expected,
            found,
        } => {
            let clean_found = single_line(found);
            let found_label = if clean_found.is_empty() {
                "empty --version output"
            } else {
                &clean_found
            };
            Some(format!(
                "{expected} is needed on {machine} at {bin_path}, found {found_label} — {fix}"
            ))
        }
        Handshake::Missing { bin_path, expected } => Some(format!(
            "{expected} is needed on {machine} at {bin_path}, none found — {fix}"
        )),
        Handshake::Match { .. } | Handshake::Unreachable { .. } => None,
    }
}

pub(crate) fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Probe `<machine state>/backlot/remote/bin/backlot --version` via `machine.exec{on}`
/// and return `(handshake, newly_resolved_state_dir)`.
pub(crate) async fn handshake(
    client: &Client,
    machine: &str,
    expected: &str,
    known_state_dir: Option<&str>,
    known_worker_dir: Option<&str>,
) -> Result<(Handshake, Option<String>), Fail> {
    let mut newly_resolved_state = None;
    let bin_path = if let Some(worker) = known_worker_dir {
        workareas::machine_bin_for_base(worker)
    } else if let Some(state_dir) = known_state_dir {
        workareas::machine_bin_path(state_dir)
    } else {
        let state = match resolve_state_dir(client, machine).await? {
            Ok(state) => state,
            Err(unreach) => return Ok((unreach, None)),
        };
        let path = workareas::machine_bin_path(&state);
        newly_resolved_state = Some(state);
        path
    };
    let h = probe_version_at(client, machine, &bin_path, expected).await?;
    Ok((h, newly_resolved_state))
}

async fn resolve_state_dir(
    client: &Client,
    machine: &str,
) -> Result<Result<String, Handshake>, Fail> {
    let params = ExecParams {
        on: Some(machine.to_string()),
        line: Some(state_dir_sh().to_string()),
        timeout: Some(HANDSHAKE_TIMEOUT_SECS),
        ..Default::default()
    };
    let res = match exec_allowing_unreachable(client, params).await? {
        Ok(res) => res,
        Err(reason) => return Ok(Err(Handshake::Unreachable { reason })),
    };
    if res.code.unwrap_or(-1) != 0 {
        let err = single_line(&res.stderr_text().unwrap_or_default());
        let reason = if err.is_empty() {
            format!("state dir probe exited {:?}", res.code)
        } else {
            err
        };
        return Ok(Err(Handshake::Unreachable { reason }));
    }
    let trimmed = res.stdout_text().unwrap_or_default().trim().to_string();
    if trimmed.is_empty() {
        return Ok(Err(Handshake::Unreachable {
            reason: "the machine's state dir was empty".into(),
        }));
    }
    Ok(Ok(trimmed))
}

async fn probe_version_at(
    client: &Client,
    machine: &str,
    bin_path: &str,
    expected: &str,
) -> Result<Handshake, Fail> {
    let params = ExecParams {
        on: Some(machine.to_string()),
        argv: vec![bin_path.to_string(), "--version".to_string()],
        timeout: Some(HANDSHAKE_TIMEOUT_SECS),
        ..Default::default()
    };
    match client.machine_exec(params).await {
        Ok(res) if res.timed_out => Ok(Handshake::Unreachable {
            reason: "version probe timed out".into(),
        }),
        Ok(res) if res.truncated => Ok(Handshake::Unreachable {
            reason: "version probe output was truncated".into(),
        }),
        Ok(res) => Ok(classify_version_exec(&res, bin_path, expected)),
        Err(CallError::Closed) | Err(CallError::Protocol(_)) => Err(Fail::Core(
            "lost the hc core connection during version handshake".into(),
        )),
        Err(CallError::Timeout) => Ok(Handshake::Unreachable {
            reason: "version probe timed out".into(),
        }),
        Err(CallError::Unsupported { reason, .. }) => Ok(Handshake::Unreachable { reason }),
        Err(CallError::Rpc(rpc)) => {
            if matches!(rpc.kind(), Some("spawn_failed" | "not_found"))
                || is_missing_msg(&rpc.message)
                || rpc.hint().is_some_and(is_missing_msg)
            {
                Ok(Handshake::Missing {
                    bin_path: bin_path.to_string(),
                    expected: expected.to_string(),
                })
            } else {
                Ok(Handshake::Unreachable {
                    reason: rpc.message,
                })
            }
        }
        Err(other) => Ok(Handshake::Unreachable {
            reason: other.to_string(),
        }),
    }
}

fn classify_version_exec(res: &ExecResult, bin_path: &str, expected: &str) -> Handshake {
    let stdout = res
        .stdout_text()
        .unwrap_or_default()
        .trim_end_matches(&['\r', '\n'][..])
        .to_string();
    let stderr = res.stderr_text().unwrap_or_default();
    if res.code == Some(0) {
        if stdout == expected {
            Handshake::Match {
                bin_path: bin_path.to_string(),
                version: stdout,
            }
        } else {
            Handshake::Mismatch {
                bin_path: bin_path.to_string(),
                expected: expected.to_string(),
                found: stdout,
            }
        }
    } else if res.code == Some(127) || is_missing_msg(&stderr) {
        Handshake::Missing {
            bin_path: bin_path.to_string(),
            expected: expected.to_string(),
        }
    } else {
        let found = if !stdout.is_empty() {
            stdout
        } else {
            let err = single_line(&stderr);
            if err.is_empty() {
                format!("exit {}", res.code.unwrap_or(-1))
            } else {
                format!("exit {} ({err})", res.code.unwrap_or(-1))
            }
        };
        Handshake::Mismatch {
            bin_path: bin_path.to_string(),
            expected: expected.to_string(),
            found,
        }
    }
}

fn is_missing_msg(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.contains("no such file") || lower.contains("not found") || lower.contains("enoent")
}

async fn exec_allowing_unreachable(
    client: &Client,
    params: ExecParams,
) -> Result<Result<ExecResult, String>, Fail> {
    match client.machine_exec(params).await {
        Ok(res) if res.timed_out => Ok(Err("machine.exec timed out".into())),
        Ok(res) if res.truncated => Ok(Err("machine.exec output was truncated".into())),
        Ok(res) => Ok(Ok(res)),
        Err(CallError::Closed) | Err(CallError::Protocol(_)) => {
            Err(Fail::Core("lost the hc core connection".into()))
        }
        Err(CallError::Timeout) => Ok(Err("machine.exec timed out".into())),
        Err(CallError::Unsupported { reason, .. }) => Ok(Err(reason)),
        Err(CallError::Rpc(rpc)) => Ok(Err(rpc.message)),
        Err(other) => Ok(Err(other.to_string())),
    }
}

pub(crate) async fn exec_raw(
    client: &Client,
    params: ExecParams,
    what: &str,
) -> Result<ExecResult, Fail> {
    match client.machine_exec(params).await {
        Ok(res) if res.timed_out => Err(Fail::refused(format!("{what}: timed out"))),
        Ok(res) if res.truncated => Err(Fail::refused(format!("{what}: output truncated"))),
        Ok(res) => Ok(res),
        Err(CallError::Closed) | Err(CallError::Protocol(_)) => Err(Fail::call(CallError::Closed)),
        Err(CallError::Timeout) => Err(Fail::refused(format!("{what}: timed out"))),
        Err(CallError::Unsupported { reason, .. }) => {
            Err(Fail::refused(format!("{what}: {reason}")))
        }
        Err(CallError::Rpc(rpc)) => Err(Fail::refused(format!("{what}: {}", rpc.message))),
        Err(other) => Err(Fail::refused(format!("{what}: {other}"))),
    }
}

pub(crate) async fn exec_checked(
    client: &Client,
    params: ExecParams,
    what: &str,
) -> Result<ExecResult, Fail> {
    let out = exec_raw(client, params, what).await?;
    if out.code == Some(0) {
        return Ok(out);
    }
    let detail = single_line(&out.stderr_text().unwrap_or_default());
    Err(Fail::refused(if detail.is_empty() {
        format!("{what}: exited {:?}", out.code)
    } else {
        format!("{what}: {detail}")
    }))
}

/// Record a completion stamp on the hub state directory so a running stage
/// notices an out-of-band `machine install` on its next tick.
pub(crate) fn write_install_stamp(base: &Path, machine: &str) {
    if !crate::cli::valid_machine_name(machine) {
        return;
    }
    let dir = base.join("machines");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    static STAMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = STAMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = format!("{}-{seq}", crate::live::now_ms());
    let path = install_stamp_path(base, machine);
    let _ = std::fs::write(path, stamp);
}

pub(crate) fn read_install_stamp(base: &Path, machine: &str) -> Option<String> {
    if !crate::cli::valid_machine_name(machine) {
        return None;
    }
    std::fs::read_to_string(install_stamp_path(base, machine)).ok()
}

fn install_stamp_path(base: &Path, machine: &str) -> PathBuf {
    base.join("machines").join(format!("{machine}.stamp"))
}

/// CLI entrypoint for `backlot machine install <machine>`.
pub(crate) fn run_cli_install(
    common: &crate::args::Common,
    env: &crate::cli::Env,
    machine: &str,
) -> Result<String, Fail> {
    crate::link::runtime()?.block_on(async {
        let link = crate::link::connect(
            env,
            common.session.as_deref().map(std::ffi::OsStr::new),
            common.remote.as_deref(),
        )
        .await?;
        let hub_base = match crate::store::env_nonempty(&env.vars, "BACKLOT_STATE_DIR") {
            Some(d) => PathBuf::from(d),
            None => crate::server_lock::effective_base(&env.vars, &link.core_id)?,
        };
        let out = crate::machine_install::install_for_env(&link.client, machine, env).await?;
        write_install_stamp(&hub_base, machine);
        Ok(out.message(machine))
    })
}

/// Preflight check for `studio new --machine <m>` (`--dry-run`, `--interactive`,
/// or real creation). `Missing` / `Mismatch` refuses unless `install` is set.
pub(crate) fn preflight_studio_new(
    common: &crate::args::Common,
    env: &crate::cli::Env,
    hub_base: &Path,
    machine: &str,
    install: bool,
) -> Result<(), Fail> {
    let has_core_pin = common.session.is_some()
        || common.remote.is_some()
        || env.get("HC_SESSION").is_some()
        || env.get("HC_CORE_SOCKET").is_some()
        || env.get("HC_SOCKET").is_some();
    if crate::store::env_nonempty(&env.vars, "BACKLOT_STATE_DIR").is_some() && !has_core_pin {
        if install {
            return Err(Fail::refused(
                "cannot reach the hc core: set HC_SESSION or HC_SOCKET alongside BACKLOT_STATE_DIR to run --install",
            ));
        }
        return Ok(());
    }
    crate::link::runtime()?.block_on(async {
        let link = match crate::link::connect(
            env,
            common.session.as_deref().map(std::ffi::OsStr::new),
            common.remote.as_deref(),
        )
        .await
        {
            Ok(link) => link,
            Err(err) if install => return Err(err),
            Err(_) => return Ok(()),
        };
        let expected = crate::version::version_text();
        let (h, _) = handshake(&link.client, machine, &expected, None, None).await?;
        match h {
            Handshake::Match { .. } => Ok(()),
            Handshake::Unreachable { reason } => {
                if install {
                    Err(Fail::refused(format!(
                        "cannot reach machine '{machine}': {reason}"
                    )))
                } else {
                    Ok(())
                }
            }
            Handshake::Missing { .. } | Handshake::Mismatch { .. } => {
                if install {
                    crate::machine_install::install_for_env(&link.client, machine, env).await?;
                    write_install_stamp(hub_base, machine);
                    Ok(())
                } else {
                    Err(Fail::refused(
                        format_mismatch_line(machine, &h, true)
                            .expect("missing or mismatch formats a line"),
                    ))
                }
            }
        }
    })
}
