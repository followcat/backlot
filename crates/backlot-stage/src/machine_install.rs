//! Remote installation of `backlot` onto a machine (B4 slice 8).
//!
//! Same OS/arch streams the hub's own executable over `machine.exec{on}`
//! `input` in 4 MB raw chunks (`cat > "$1"` then `cat >> "$1"`), checks
//! sha256 (`sha256sum` or `shasum -a 256`), `chmod 755`, and `--version`,
//! then atomically renames `backlot.new` over `backlot`.
//! Different OS/arch runs `install.sh` for clean release builds and checks
//! the installed commit matches the hub.

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::hollywood::sha256_hex;
use hc_proto::client::{CallError, Client};
use hc_proto::exec::ExecParams;
use hc_proto::method;

use crate::cli::Fail;
use crate::machine_backlot::{
    HANDSHAKE_TIMEOUT_SECS, Handshake, exec_checked, exec_raw, handshake, single_line,
};
use crate::version::{clean_release_version, version_text};
use crate::workareas;

pub(crate) const CHUNK_TIMEOUT_SECS: f64 = 120.0;
pub(crate) const INSTALL_TIMEOUT_SECS: f64 = 300.0;
pub(crate) const RAW_CHUNK_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MIN_CORE_VERSION: &str = "hc 0.1.22";
pub(crate) const INSTALL_URL: &str =
    "https://github.com/followcat/backlot/releases/latest/download/install.sh";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallOutcome {
    AlreadyMatched { bin_path: String, version: String },
    Installed { bin_path: String, version: String },
}

impl InstallOutcome {
    pub(crate) fn message(&self, machine: &str) -> String {
        match self {
            InstallOutcome::AlreadyMatched { bin_path, version } => {
                format!("{machine} already has matching {version} at {bin_path}")
            }
            InstallOutcome::Installed { bin_path, version } => {
                format!("installed {version} on {machine} at {bin_path}")
            }
        }
    }
}

pub(crate) struct InstallConfig<'a> {
    pub hub_version: String,
    pub hub_os: String,
    pub hub_arch: String,
    pub payload: Option<&'a [u8]>,
    pub install_url: &'a str,
}

impl Default for InstallConfig<'_> {
    fn default() -> Self {
        Self {
            hub_version: version_text(),
            hub_os: normalize_os(std::env::consts::OS),
            hub_arch: normalize_arch(std::env::consts::ARCH),
            payload: None,
            install_url: INSTALL_URL,
        }
    }
}

struct Target<'a> {
    machine: &'a str,
    bin_dir: &'a str,
    bin_path: &'a str,
    os: &'a str,
    arch: &'a str,
    hub_version: &'a str,
    install_url: &'a str,
}

fn exec_on(machine: &str, argv: Vec<String>, timeout: f64) -> ExecParams {
    ExecParams {
        on: Some(machine.to_string()),
        argv,
        timeout: Some(timeout),
        ..Default::default()
    }
}

fn sargs(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// Run `backlot machine install <machine>` (and `studio new --machine --install`).
pub(crate) async fn install_on_client(
    client: &Client,
    machine: &str,
    cfg: &InstallConfig<'_>,
) -> Result<InstallOutcome, Fail> {
    if let Some(reason) = client.explain_unavailable(method::MACHINE_EXEC) {
        return Err(Fail::refused(format!(
            "cannot install on '{machine}': {reason} (needs {MIN_CORE_VERSION})"
        )));
    }
    let (probe, state_dir) = handshake(client, machine, &cfg.hub_version, None, None).await?;
    let bin_path = match probe {
        Handshake::Match { bin_path, version } => {
            return Ok(InstallOutcome::AlreadyMatched { bin_path, version });
        }
        Handshake::Unreachable { reason } => {
            return Err(Fail::refused(format!(
                "cannot reach machine '{machine}': {reason}"
            )));
        }
        Handshake::Missing { bin_path, .. } | Handshake::Mismatch { bin_path, .. } => bin_path,
    };
    let bin_dir = match state_dir {
        Some(sd) => workareas::machine_bin_dir(&sd),
        None => Path::new(&bin_path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| Fail::refused(format!("invalid machine binary path '{bin_path}'")))?,
    };
    let (os, arch) = probe_platform(client, machine).await?;
    let target = Target {
        machine,
        bin_dir: &bin_dir,
        bin_path: &bin_path,
        os: &os,
        arch: &arch,
        hub_version: &cfg.hub_version,
        install_url: cfg.install_url,
    };
    if target.os == cfg.hub_os && target.arch == cfg.hub_arch {
        let owned;
        let bytes = match cfg.payload {
            Some(b) => b,
            None => {
                owned = read_hub_executable()?;
                &owned
            }
        };
        install_same_arch(client, &target, bytes).await?;
    } else {
        install_release(client, &target).await?;
    }
    Ok(InstallOutcome::Installed {
        bin_path,
        version: cfg.hub_version.clone(),
    })
}

async fn probe_platform(client: &Client, machine: &str) -> Result<(String, String), Fail> {
    let out = exec_checked(
        client,
        exec_on(machine, sargs(&["uname", "-sm"]), HANDSHAKE_TIMEOUT_SECS),
        &format!("probe platform on '{machine}'"),
    )
    .await?;
    let text = out.stdout_text().unwrap_or_default();
    let mut parts = text.split_whitespace();
    let (Some(sys), Some(arch)) = (parts.next(), parts.next()) else {
        return Err(Fail::refused(format!(
            "cannot parse `uname -sm` on '{machine}': {}",
            single_line(&text)
        )));
    };
    Ok((normalize_os(sys), normalize_arch(arch)))
}

fn normalize_os(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" | "darwin" => "darwin".into(),
        other => other.to_string(),
    }
}

fn normalize_arch(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "aarch64" | "arm64" => "arm64".into(),
        "x86_64" | "amd64" => "x86_64".into(),
        other => other.to_string(),
    }
}

fn read_hub_executable() -> Result<Vec<u8>, Fail> {
    let raw = std::env::current_exe().map_err(|e| Fail::refused(format!("current_exe: {e}")))?;
    let exe = crate::runners::claude::live_exe(raw, |p| p.exists());
    std::fs::read(&exe).map_err(|e| Fail::refused(format!("read {}: {e}", exe.display())))
}

async fn install_same_arch(client: &Client, target: &Target<'_>, bytes: &[u8]) -> Result<(), Fail> {
    if bytes.is_empty() {
        return Err(Fail::refused("hub backlot executable is empty"));
    }
    probe_exec_input(client, target.machine).await?;
    let mkdir = sargs(&["mkdir", "-p", target.bin_dir]);
    let mkdir_err = format!("create {} on '{}'", target.bin_dir, target.machine);
    exec_checked(
        client,
        exec_on(target.machine, mkdir, HANDSHAKE_TIMEOUT_SECS),
        &mkdir_err,
    )
    .await?;

    let new_path = format!("{}.new", target.bin_path);
    let expected_sha = sha256_hex(bytes);
    let step = same_arch_upload_and_swap(client, target, &new_path, bytes, &expected_sha).await;
    if step.is_err() {
        let rm = exec_on(
            target.machine,
            sargs(&["rm", "-f", &new_path]),
            HANDSHAKE_TIMEOUT_SECS,
        );
        let _ = client.machine_exec(rm).await;
    }
    step
}

async fn probe_exec_input(client: &Client, machine: &str) -> Result<(), Fail> {
    let mut params = exec_on(
        machine,
        sargs(&["sh", "-c", r#"[ "$(cat)" = "ok" ]"#]),
        HANDSHAKE_TIMEOUT_SECS,
    );
    params.input = Some(hc_proto::base64::encode(b"ok"));
    let reject = || {
        Fail::refused(format!(
            "hc core for machine '{machine}' does not support machine.exec input (needs {MIN_CORE_VERSION} or later)"
        ))
    };
    match client.machine_exec(params).await {
        Ok(res) if res.code == Some(0) && !res.timed_out => Ok(()),
        Ok(_) => Err(reject()),
        Err(CallError::Rpc(rpc)) if rpc.is_kind("invalid_params") => Err(reject()),
        Err(CallError::Rpc(rpc)) => Err(Fail::refused(format!(
            "probe machine '{machine}': {}",
            rpc.message
        ))),
        Err(e) => Err(Fail::call(e)),
    }
}

async fn same_arch_upload_and_swap(
    client: &Client,
    target: &Target<'_>,
    new_path: &str,
    bytes: &[u8],
    expected_sha: &str,
) -> Result<(), Fail> {
    for (idx, chunk) in bytes.chunks(RAW_CHUNK_BYTES).enumerate() {
        let script = if idx == 0 {
            r#"cat > "$1""#
        } else {
            r#"cat >> "$1""#
        };
        let mut params = exec_on(
            target.machine,
            sargs(&["sh", "-c", script, "sh", new_path]),
            CHUNK_TIMEOUT_SECS,
        );
        params.input = Some(hc_proto::base64::encode(chunk));
        let what = format!(
            "write chunk {} to {new_path} on '{}'",
            idx + 1,
            target.machine
        );
        exec_checked(client, params, &what).await?;
    }
    verify_remote_sha(client, target.machine, new_path, expected_sha).await?;
    let chmod_err = format!("chmod {new_path} on '{}'", target.machine);
    exec_checked(
        client,
        exec_on(
            target.machine,
            sargs(&["chmod", "755", new_path]),
            HANDSHAKE_TIMEOUT_SECS,
        ),
        &chmod_err,
    )
    .await?;

    let ver_err = format!("verify {new_path} --version on '{}'", target.machine);
    let ver_out = exec_checked(
        client,
        exec_on(
            target.machine,
            sargs(&[new_path, "--version"]),
            HANDSHAKE_TIMEOUT_SECS,
        ),
        &ver_err,
    )
    .await?;
    let got_ver = ver_out
        .stdout_text()
        .unwrap_or_default()
        .trim_end_matches(&['\r', '\n'][..])
        .to_string();
    if got_ver != target.hub_version {
        return Err(Fail::refused(format!(
            "uploaded {new_path} on '{}' reported '{got_ver}', expected '{}'",
            target.machine, target.hub_version
        )));
    }
    let mv_err = format!("install {} on '{}'", target.bin_path, target.machine);
    exec_checked(
        client,
        exec_on(
            target.machine,
            sargs(&["mv", "-f", new_path, target.bin_path]),
            HANDSHAKE_TIMEOUT_SECS,
        ),
        &mv_err,
    )
    .await
    .map(|_| ())
}

async fn verify_remote_sha(
    client: &Client,
    machine: &str,
    new_path: &str,
    expected_sha: &str,
) -> Result<(), Fail> {
    let script = r#"if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1"; else exit 127; fi"#;
    let sha_out = exec_raw(
        client,
        exec_on(
            machine,
            sargs(&["sh", "-c", script, "sh", new_path]),
            HANDSHAKE_TIMEOUT_SECS,
        ),
        &format!("hash {new_path} on '{machine}'"),
    )
    .await?;
    if sha_out.code == Some(127) {
        return Err(Fail::refused(format!(
            "machine '{machine}' has neither sha256sum nor shasum to verify {new_path}"
        )));
    }
    if sha_out.code != Some(0) {
        return Err(Fail::refused(format!(
            "sha256 check failed on '{machine}': {}",
            single_line(&sha_out.stderr_text().unwrap_or_default())
        )));
    }
    let got_sha = sha_out
        .stdout_text()
        .unwrap_or_default()
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if got_sha != expected_sha {
        return Err(Fail::refused(format!(
            "sha256 mismatch for {new_path} on '{machine}': expected {expected_sha}, got {got_sha}"
        )));
    }
    Ok(())
}

async fn install_release(client: &Client, target: &Target<'_>) -> Result<(), Fail> {
    let dev_err = || {
        Fail::refused(format!(
            "the hub runs a development build ({}); a {}/{} machine needs a release build on the hub",
            target.hub_version, target.os, target.arch
        ))
    };
    let Some(ver) = clean_release_version(target.hub_version) else {
        return Err(dev_err());
    };
    let line = format!(
        "curl -fsSL {} | sh",
        crate::runners::claude::sh_quote(target.install_url)
    );
    exec_checked(
        client,
        ExecParams {
            on: Some(target.machine.to_string()),
            line: Some(line),
            env: BTreeMap::from([
                ("BACKLOT_INSTALL_DIR".into(), target.bin_dir.to_string()),
                ("BACKLOT_VERSION".into(), format!("v{ver}")),
                ("BACKLOT_SKIP_CORE".into(), "1".into()),
            ]),
            timeout: Some(INSTALL_TIMEOUT_SECS),
            ..Default::default()
        },
        &format!("run release installer on '{}'", target.machine),
    )
    .await?;

    let ver_res = exec_raw(
        client,
        exec_on(
            target.machine,
            sargs(&[target.bin_path, "--version"]),
            HANDSHAKE_TIMEOUT_SECS,
        ),
        &format!(
            "verify installed {} --version on '{}'",
            target.bin_path, target.machine
        ),
    )
    .await;
    let matched = matches!(
        ver_res,
        Ok(ref out) if out.code == Some(0) && out.stdout_text().unwrap_or_default().trim_end_matches(&['\r', '\n'][..]) == target.hub_version
    );
    if !matched {
        let rm = exec_on(
            target.machine,
            sargs(&["rm", "-f", target.bin_path]),
            HANDSHAKE_TIMEOUT_SECS,
        );
        let _ = client.machine_exec(rm).await;
        return Err(dev_err());
    }
    Ok(())
}

pub(crate) async fn install_for_env(
    client: &Client,
    machine: &str,
    env: &crate::cli::Env,
) -> Result<InstallOutcome, Fail> {
    #[cfg(test)]
    if let Some(path) = env.get("BACKLOT_TEST_HUB_EXE") {
        let bytes = std::fs::read(path).map_err(|e| Fail::refused(format!("read {path}: {e}")))?;
        let cfg = InstallConfig {
            payload: Some(&bytes),
            ..Default::default()
        };
        return install_on_client(client, machine, &cfg).await;
    }
    let _ = env;
    install_on_client(client, machine, &InstallConfig::default()).await
}
