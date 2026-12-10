//! Handshake and remote installation tests (B4 slice 8).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;

use backlot_model::hollywood::sha256_hex;
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};
use hc_proto::exec::{ExecParams, ExecResult};

use crate::driver::HcRemoteDriver;
use crate::machine_backlot::{
    Handshake, format_mismatch_line, read_install_stamp, write_install_stamp,
};
use crate::machine_install::{InstallConfig, InstallOutcome, RAW_CHUNK_BYTES, install_on_client};
use crate::server_fake_core::{ExecErrorScript, ExecScript, FakeHcCore};
use crate::test_support::TestDir;
use crate::version::version_text;

fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-mbin-{name}"))
}

async fn connect_fake(core: &FakeHcCore, base: &Path) -> Client {
    let ep = Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: base.to_path_buf(),
        config: base.join("config.toml"),
    });
    Client::connect(&ep, None).await.expect("connect fake core")
}

/// Execute `params` against the real `/bin/sh` / OS tools on the test machine,
/// mapping `$HOME`/`$XDG_STATE_HOME` to `remote_state`.
fn install_real_shell_remote(core: &FakeHcCore, remote_state: &Path, uname_sm: &'static str) {
    let state_s = remote_state.to_string_lossy().into_owned();
    let bin_dir = crate::workareas::machine_bin_dir(&state_s);
    let bin_path = crate::workareas::machine_bin_path(&state_s);
    core.set_exec_handler(Arc::new(move |params: &ExecParams| {
        if params.argv.first().map(String::as_str) == Some("uname") {
            return Some(Ok(exec_ok(format!("{uname_sm}\n"), String::new(), 0)));
        }
        if params.line.as_deref() == Some(crate::workareas::state_dir_sh()) {
            return Some(Ok(exec_ok(state_s.clone(), String::new(), 0)));
        }
        let mut cmd = if let Some(line) = &params.line {
            let mut c = Command::new("/bin/sh");
            c.arg("-c").arg(line);
            c
        } else if let Some((prog, rest)) = params.argv.split_first() {
            // If probing a missing binary directly (`.../bin/backlot`), match
            // hc's `spawn_failed` RPC error when absent.
            if (prog == &bin_path || prog == &format!("{bin_dir}/backlot.new"))
                && !Path::new(prog).exists()
            {
                return Some(Err(hc_proto::jsonrpc::RpcError::new(
                    -32000,
                    "spawn_failed",
                    "No such file or directory",
                    "",
                )));
            }
            let mut c = Command::new(prog);
            c.args(rest);
            c
        } else {
            return None;
        };
        cmd.envs(&params.env);
        cmd.env("XDG_STATE_HOME", &state_s);
        if let Some(ref cwd) = params.cwd {
            cmd.current_dir(cwd);
        }
        if let Some(ref b64) = params.input {
            let raw = hc_proto::base64::decode(b64).expect("valid base64 input");
            cmd.stdin(Stdio::piped());
            let mut child = cmd.spawn().expect("spawn sh command");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&raw)
                .expect("write stdin");
            let out = child.wait_with_output().expect("wait child");
            Some(Ok(ExecResult {
                stdout: hc_proto::base64::encode(&out.stdout),
                stderr: hc_proto::base64::encode(&out.stderr),
                code: out.status.code(),
                signal: None,
                timed_out: false,
                truncated: false,
                ms: 1,
            }))
        } else {
            cmd.stdin(Stdio::null());
            let out = cmd.output().expect("run child");
            Some(Ok(ExecResult {
                stdout: hc_proto::base64::encode(&out.stdout),
                stderr: hc_proto::base64::encode(&out.stderr),
                code: out.status.code(),
                signal: None,
                timed_out: false,
                truncated: false,
                ms: 1,
            }))
        }
    }));
}

fn exec_ok(stdout: String, stderr: String, code: i32) -> ExecResult {
    ExecResult {
        stdout: hc_proto::base64::encode(stdout.as_bytes()),
        stderr: hc_proto::base64::encode(stderr.as_bytes()),
        code: Some(code),
        signal: None,
        timed_out: false,
        truncated: false,
        ms: 1,
    }
}

fn version_script_payload(version_line: &str, min_bytes: usize) -> Vec<u8> {
    let mut out = format!("#!/bin/sh\nprintf '%s\\n' '{version_line}'\n").into_bytes();
    if out.len() < min_bytes {
        out.push(b'#');
        out.resize(min_bytes, b'x');
        out.push(b'\n');
    }
    out
}

#[tokio::test]
async fn handshake_distinguishes_match_missing_mismatch_and_unreachable() {
    let root = tmp("handshake");
    let state = "/home/user/.local/state";
    let expected = version_text();
    let bin = crate::workareas::machine_bin_path(state);
    let drv = HcRemoteDriver::with_exec(
        "host-b",
        crate::driver::shared_git(),
        Arc::new(|_| unreachable!()),
    );

    // 1. Exact Match
    let core = FakeHcCore::spawn(root.join("m.sock"), "core-a");
    core.script_backlot_match(state);
    let c = connect_fake(&core, &root).await;
    let (h, sd) = drv.probe_backlot(&c, None, None).await.unwrap();
    assert_eq!(sd.as_deref(), Some(state));
    assert_eq!(
        h,
        Handshake::Match {
            bin_path: bin.clone(),
            version: expected.clone(),
        }
    );

    // 2. Missing (spawn_failed)
    let core = FakeHcCore::spawn(root.join("miss.sock"), "core-a");
    core.script_state_dir(state);
    core.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin.clone(), "--version".into()]),
        line: None,
        require_input: false,
        kind: "spawn_failed".into(),
        message: "No such file or directory".into(),
        once: false,
    });
    let c = connect_fake(&core, &root).await;
    let (h, _) = drv.probe_backlot(&c, None, None).await.unwrap();
    assert_eq!(
        h,
        Handshake::Missing {
            bin_path: bin.clone(),
            expected: expected.clone(),
        }
    );
    let line = format_mismatch_line("host-b", &h, true).unwrap();
    assert!(line.contains(&expected), "{line}");
    assert!(line.contains(&bin), "{line}");
    assert!(line.contains("add --install"), "{line}");
    assert!(line.contains("backlot machine install host-b"), "{line}");

    // 3. Mismatch (older build)
    let core = FakeHcCore::spawn(root.join("mm.sock"), "core-a");
    core.script_state_dir(state);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin.clone(), "--version".into()]),
        line: None,
        stdout: "backlot 0.3.0 (8a668d400001)\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    let c = connect_fake(&core, &root).await;
    let (h, _) = drv.probe_backlot(&c, None, None).await.unwrap();
    assert_eq!(
        h,
        Handshake::Mismatch {
            bin_path: bin.clone(),
            expected: expected.clone(),
            found: "backlot 0.3.0 (8a668d400001)".into(),
        }
    );
    let line = format_mismatch_line("host-b", &h, false).unwrap();
    assert!(line.contains("backlot 0.3.0 (8a668d400001)"), "{line}");
    assert!(line.contains("backlot machine install host-b"), "{line}");

    // 4. Exact-line enforcement: trailing -dirty makes identical semver+hash mismatch.
    let dirty_line = format!("{expected}-dirty");
    let core = FakeHcCore::spawn(root.join("dirty.sock"), "core-a");
    core.script_state_dir(state);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin.clone(), "--version".into()]),
        line: None,
        stdout: format!("{dirty_line}\n"),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    let c = connect_fake(&core, &root).await;
    let (h, _) = drv.probe_backlot(&c, None, None).await.unwrap();
    assert!(matches!(h, Handshake::Mismatch { found, .. } if found == dirty_line));

    // 5. Unreachable (unavailable RPC)
    let core = FakeHcCore::spawn(root.join("unr.sock"), "core-a");
    core.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: None,
        line: None,
        require_input: false,
        kind: "unavailable".into(),
        message: "machine ssh line down".into(),
        once: false,
    });
    let c = connect_fake(&core, &root).await;
    let (h, _) = drv.probe_backlot(&c, None, None).await.unwrap();
    assert!(matches!(h, Handshake::Unreachable { .. }), "{h:?}");
}

#[tokio::test]
async fn same_arch_install_streams_over_8mb_verifies_swaps_and_is_idempotent() {
    let root = tmp("same-arch");
    let remote_state = root.join("remote-state");
    let payload = version_script_payload(&version_text(), 9 * 1024 * 1024 + 123);
    assert!(payload.len() > 2 * RAW_CHUNK_BYTES);

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    install_real_shell_remote(&core, &remote_state, "Linux x86_64");
    let client = connect_fake(&core, &root).await;

    let cfg = InstallConfig {
        hub_version: version_text(),
        hub_os: "linux".into(),
        hub_arch: "x86_64".into(),
        payload: Some(&payload),
        install_url: "https://example.invalid/install.sh",
    };

    let out = install_on_client(&client, "host-b", &cfg)
        .await
        .expect("install > 8 MB payload");
    let bin_path = crate::workareas::machine_bin_path(&remote_state.to_string_lossy());
    let new_path = format!("{bin_path}.new");
    assert_eq!(
        out,
        InstallOutcome::Installed {
            bin_path: bin_path.clone(),
            version: version_text(),
        }
    );
    assert!(out.message("host-b").contains("installed "));
    write_install_stamp(&root, "host-b");
    assert!(read_install_stamp(&root, "host-b").is_some());
    assert!(!Path::new(&new_path).exists(), ".new must be renamed away");
    let installed_bytes = std::fs::read(&bin_path).expect("installed binary exists");
    assert_eq!(sha256_hex(&installed_bytes), sha256_hex(&payload));

    let execs = core.execs();
    let chunk_execs: Vec<_> = execs
        .iter()
        .filter(|e| {
            e.argv.get(2).map(String::as_str) == Some(r#"cat > "$1""#)
                || e.argv.get(2).map(String::as_str) == Some(r#"cat >> "$1""#)
        })
        .collect();
    assert_eq!(chunk_execs.len(), 3, "9+ MB splits into 3x 4 MB chunks");
    assert_eq!(chunk_execs[0].argv[2], r#"cat > "$1""#);
    assert_eq!(chunk_execs[1].argv[2], r#"cat >> "$1""#);
    assert_eq!(chunk_execs[2].argv[2], r#"cat >> "$1""#);

    let probe_pos = execs
        .iter()
        .position(|e| e.argv.get(2).map(String::as_str) == Some(r#"[ "$(cat)" = "ok" ]"#))
        .expect("tiny input probe ran");
    let first_chunk_pos = execs
        .iter()
        .position(|e| e.argv.get(2).map(String::as_str) == Some(r#"cat > "$1""#))
        .unwrap();
    assert!(probe_pos < first_chunk_pos, "tiny probe runs before chunks");

    // Second run: idempotent, writes nothing and transfers zero chunks.
    let pre_execs = core.execs().len();
    let out2 = install_on_client(&client, "host-b", &cfg)
        .await
        .expect("second install is idempotent");
    assert_eq!(
        out2,
        InstallOutcome::AlreadyMatched {
            bin_path,
            version: version_text(),
        }
    );
    assert!(out2.message("host-b").contains("already has matching "));
    let delta = &core.execs()[pre_execs..];
    assert_eq!(
        delta.len(),
        2,
        "only state_dir + --version probe: {delta:?}"
    );
}

#[tokio::test]
async fn same_arch_hash_and_version_failures_keep_old_binary_and_remove_new() {
    let root = tmp("fail-cleanup");
    let remote_state = root.join("remote-state");
    let state_s = remote_state.to_string_lossy().into_owned();
    let bin_path = crate::workareas::machine_bin_path(&state_s);
    let new_path = format!("{bin_path}.new");
    std::fs::create_dir_all(Path::new(&bin_path).parent().unwrap()).unwrap();

    // Case 1: sha256 mismatch keeps existing binary and deletes .new
    let old_script = b"#!/bin/sh\necho 'backlot 0.3.0 (oldbuild0001)'\n";
    std::fs::write(&bin_path, old_script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let good_payload = version_script_payload(&version_text(), 64);

    let core = FakeHcCore::spawn(root.join("sha.sock"), "core-a");
    let rs1 = remote_state.clone();
    let new_path_hook = new_path.clone();
    core.set_exec_handler(Arc::new(move |params: &ExecParams| {
        if params.argv.first().map(String::as_str) == Some("uname") {
            return Some(Ok(exec_ok("Linux x86_64\n".into(), String::new(), 0)));
        }
        if params.line.as_deref() == Some(crate::workareas::state_dir_sh()) {
            return Some(Ok(exec_ok(
                rs1.to_string_lossy().into_owned(),
                String::new(),
                0,
            )));
        }
        if params.argv.get(2).is_some_and(|s| s.contains("sha256sum")) {
            return Some(Ok(exec_ok(
                format!("{}  {new_path_hook}\n", "0".repeat(64)),
                String::new(),
                0,
            )));
        }
        let prog = params.argv.first()?;
        let mut cmd = Command::new(prog);
        cmd.args(&params.argv[1..]).envs(&params.env);
        if let Some(ref b64) = params.input {
            let raw = hc_proto::base64::decode(b64).unwrap();
            cmd.stdin(Stdio::piped());
            let mut ch = cmd.spawn().unwrap();
            ch.stdin.take().unwrap().write_all(&raw).unwrap();
            let o = ch.wait_with_output().unwrap();
            return Some(Ok(ExecResult {
                stdout: hc_proto::base64::encode(&o.stdout),
                stderr: hc_proto::base64::encode(&o.stderr),
                code: o.status.code(),
                signal: None,
                timed_out: false,
                truncated: false,
                ms: 1,
            }));
        }
        let o = cmd.output().unwrap();
        Some(Ok(ExecResult {
            stdout: hc_proto::base64::encode(&o.stdout),
            stderr: hc_proto::base64::encode(&o.stderr),
            code: o.status.code(),
            signal: None,
            timed_out: false,
            truncated: false,
            ms: 1,
        }))
    }));
    let client = connect_fake(&core, &root).await;
    let cfg = InstallConfig {
        hub_version: version_text(),
        hub_os: "linux".into(),
        hub_arch: "x86_64".into(),
        payload: Some(&good_payload),
        install_url: "https://example.invalid/install.sh",
    };
    let err = install_on_client(&client, "host-b", &cfg)
        .await
        .unwrap_err();
    assert!(err.message().contains("sha256 mismatch"), "{err:?}");
    assert!(
        !Path::new(&new_path).exists(),
        ".new removed after hash mismatch"
    );
    assert_eq!(
        std::fs::read(&bin_path).unwrap(),
        old_script,
        "old binary preserved"
    );

    // Case 2: --version mismatch keeps old binary and deletes .new
    let bad_ver_payload = version_script_payload("backlot 0.3.0 (wrong0000001)", 64);
    let core2 = FakeHcCore::spawn(root.join("ver.sock"), "core-a");
    install_real_shell_remote(&core2, &remote_state, "Linux x86_64");
    let client2 = connect_fake(&core2, &root).await;
    let cfg2 = InstallConfig {
        payload: Some(&bad_ver_payload),
        ..cfg
    };
    let err2 = install_on_client(&client2, "host-b", &cfg2)
        .await
        .unwrap_err();
    assert!(
        err2.message().contains("reported 'backlot 0.3.0"),
        "{err2:?}"
    );
    assert!(
        !Path::new(&new_path).exists(),
        ".new removed after version mismatch"
    );
    assert_eq!(
        std::fs::read(&bin_path).unwrap(),
        old_script,
        "old binary preserved"
    );
}

#[tokio::test]
async fn core_without_exec_input_fails_before_sending_chunks() {
    let root = tmp("no-input");
    let state = "/home/user/.local/state";
    let bin = crate::workareas::machine_bin_path(state);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.script_state_dir(state);
    core.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin, "--version".into()]),
        line: None,
        require_input: false,
        kind: "spawn_failed".into(),
        message: "No such file or directory".into(),
        once: false,
    });
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["uname".into(), "-sm".into()]),
        line: None,
        stdout: "Linux x86_64\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    // Reject any machine.exec carrying `input` with invalid_params (pre-0.1.22 core).
    core.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: None,
        line: None,
        require_input: true,
        kind: "invalid_params".into(),
        message: "unknown field `input`".into(),
        once: false,
    });
    let client = connect_fake(&core, &root).await;
    let big_payload = vec![b'a'; 9 * 1024 * 1024];
    let cfg = InstallConfig {
        hub_version: version_text(),
        hub_os: "linux".into(),
        hub_arch: "x86_64".into(),
        payload: Some(&big_payload),
        install_url: "https://example.invalid/install.sh",
    };
    let err = install_on_client(&client, "host-b", &cfg)
        .await
        .unwrap_err();
    assert!(err.message().contains("hc 0.1.22"), "{err:?}");
    let with_input: Vec<_> = core
        .execs()
        .into_iter()
        .filter(|e| e.input.is_some())
        .collect();
    assert_eq!(
        with_input.len(),
        1,
        "only tiny probe had input: {with_input:?}"
    );
    let raw = hc_proto::base64::decode(with_input[0].input.as_ref().unwrap()).unwrap();
    assert_eq!(raw, b"ok");
}

#[tokio::test]
async fn different_arch_uses_release_path_and_cleans_up_on_commit_mismatch() {
    let root = tmp("release");
    let remote_state = root.join("remote-state");
    let state_s = remote_state.to_string_lossy().into_owned();
    let bin_path = crate::workareas::machine_bin_path(&state_s);
    let fake_curl_dir = root.join("fake-bin");
    std::fs::create_dir_all(&fake_curl_dir).unwrap();

    // Local fake installer script placed beside a fake `curl` that serves it.
    let fake_script = root.join("fake-install.sh");
    let fake_release_bin_dir = crate::workareas::machine_bin_dir(&state_s);
    let hub_clean = "backlot 0.5.3 (99a0421abc12)";

    // 1. Development build (dirty / bare) is refused immediately without invoking curl.
    let core_dev = FakeHcCore::spawn(root.join("dev.sock"), "core-a");
    install_real_shell_remote(&core_dev, &remote_state, "Darwin arm64");
    let client_dev = connect_fake(&core_dev, &root).await;
    let dev_err = install_on_client(
        &client_dev,
        "host-b",
        &InstallConfig {
            hub_version: "backlot 0.5.3 (99a0421abc12-dirty)".into(),
            hub_os: "linux".into(),
            hub_arch: "x86_64".into(),
            payload: Some(b"unused"),
            install_url: "https://example.invalid/install.sh",
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        dev_err.message(),
        "the hub runs a development build (backlot 0.5.3 (99a0421abc12-dirty)); a darwin/arm64 machine needs a release build on the hub"
    );

    // 2. Matching clean release succeeds via installer env (`BACKLOT_INSTALL_DIR`, `BACKLOT_VERSION`, `BACKLOT_SKIP_CORE=1`).
    std::fs::write(
        &fake_script,
        format!(
            "#!/bin/sh\nmkdir -p \"$BACKLOT_INSTALL_DIR\"\nprintf '#!/bin/sh\\necho \"{hub_clean}\"\\n' > \"$BACKLOT_INSTALL_DIR/backlot\"\nchmod 755 \"$BACKLOT_INSTALL_DIR/backlot\"\necho \"ver=$BACKLOT_VERSION skip=$BACKLOT_SKIP_CORE\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        fake_curl_dir.join("curl"),
        format!("#!/bin/sh\ncat {}\n", fake_script.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            fake_curl_dir.join("curl"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let core_ok = FakeHcCore::spawn(root.join("ok.sock"), "core-a");
    let rs = remote_state.clone();
    let fcd = fake_curl_dir.clone();
    core_ok.set_exec_handler(Arc::new(move |params: &ExecParams| {
        if params.argv.first().map(String::as_str) == Some("uname") {
            return Some(Ok(exec_ok("Darwin arm64\n".into(), String::new(), 0)));
        }
        if params.line.as_deref() == Some(crate::workareas::state_dir_sh()) {
            return Some(Ok(exec_ok(
                rs.to_string_lossy().into_owned(),
                String::new(),
                0,
            )));
        }
        if let Some(prog) = params.argv.first()
            && prog.starts_with('/')
            && !Path::new(prog).exists()
        {
            return Some(Err(hc_proto::jsonrpc::RpcError::new(
                -32000,
                "spawn_failed",
                "No such file or directory",
                "",
            )));
        }
        let mut cmd = if let Some(ref line) = params.line {
            let mut c = Command::new("/bin/sh");
            c.arg("-c").arg(line);
            c
        } else {
            let mut c = Command::new(&params.argv[0]);
            c.args(&params.argv[1..]);
            c
        };
        cmd.envs(&params.env);
        let cur_path = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{}:{cur_path}", fcd.display()));
        let o = cmd.output().unwrap();
        Some(Ok(ExecResult {
            stdout: hc_proto::base64::encode(&o.stdout),
            stderr: hc_proto::base64::encode(&o.stderr),
            code: o.status.code(),
            signal: None,
            timed_out: false,
            truncated: false,
            ms: 1,
        }))
    }));
    let client_ok = connect_fake(&core_ok, &root).await;
    let installed = install_on_client(
        &client_ok,
        "host-b",
        &InstallConfig {
            hub_version: hub_clean.into(),
            hub_os: "linux".into(),
            hub_arch: "x86_64".into(),
            payload: Some(b"unused"),
            install_url: "https://example.invalid/install.sh",
        },
    )
    .await
    .expect("clean release install passes");
    assert_eq!(
        installed,
        InstallOutcome::Installed {
            bin_path: bin_path.clone(),
            version: hub_clean.into(),
        }
    );
    let inst_exec = core_ok
        .execs()
        .into_iter()
        .find(|e| e.line.as_deref().is_some_and(|l| l.contains("install.sh")))
        .expect("installer shell ran");
    assert_eq!(
        inst_exec.env.get("BACKLOT_INSTALL_DIR").map(String::as_str),
        Some(fake_release_bin_dir.as_str())
    );
    assert_eq!(
        inst_exec.env.get("BACKLOT_VERSION").map(String::as_str),
        Some("v0.5.3")
    );
    assert_eq!(
        inst_exec.env.get("BACKLOT_SKIP_CORE").map(String::as_str),
        Some("1")
    );

    // 3. Commit mismatch after install deletes installed binary and refuses.
    std::fs::remove_file(&bin_path).unwrap();
    let other_hub = "backlot 0.5.3 (deadbeef0000)";
    let mismatch = install_on_client(
        &client_ok,
        "host-b",
        &InstallConfig {
            hub_version: other_hub.into(),
            hub_os: "linux".into(),
            hub_arch: "x86_64".into(),
            payload: Some(b"unused"),
            install_url: "https://example.invalid/install.sh",
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        mismatch.message(),
        "the hub runs a development build (backlot 0.5.3 (deadbeef0000)); a darwin/arm64 machine needs a release build on the hub"
    );
    assert!(
        !Path::new(&bin_path).exists(),
        "commit-mismatched binary removed after refusal"
    );
}

#[tokio::test]
async fn same_arch_missing_sha256_tools_refuses_and_cleans_up_new() {
    let root = tmp("no-sha-tool");
    let state = "/home/user/.local/state";
    let bin = crate::workareas::machine_bin_path(state);
    let new_path = format!("{bin}.new");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.script_state_dir(state);
    core.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin, "--version".into()]),
        line: None,
        require_input: false,
        kind: "spawn_failed".into(),
        message: "No such file or directory".into(),
        once: false,
    });
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec!["uname".into(), "-sm".into()]),
        line: None,
        stdout: "Linux x86_64\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![
            "sh".into(),
            "-c".into(),
            r#"if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1"; else exit 127; fi"#.into(),
        ]),
        line: None,
        stdout: String::new(),
        stderr: String::new(),
        code: 127,
        timed_out: false,
        truncated: false,
        once: false,
    });
    let client = connect_fake(&core, &root).await;
    let payload = b"#!/bin/sh\necho ok\n";
    let err = install_on_client(
        &client,
        "host-b",
        &InstallConfig {
            hub_version: version_text(),
            hub_os: "linux".into(),
            hub_arch: "x86_64".into(),
            payload: Some(payload),
            install_url: "https://example.invalid/install.sh",
        },
    )
    .await
    .unwrap_err();
    assert!(err.message().contains("sha256sum"), "{err:?}");
    assert!(
        core.execs()
            .iter()
            .any(|e| e.argv == vec!["rm", "-f", &new_path]),
        "rm -f backlot.new ran"
    );
}

#[test]
fn cli_machine_install_runs_and_is_person_only() {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    let root = tmp("cli-person-only");
    let remote_state = root.join("remote-state");
    let fake_exe = root.join("fake-backlot");
    let expected = version_text();
    let payload = version_script_payload(&expected, 64);
    std::fs::write(&fake_exe, &payload).unwrap();
    std::fs::set_permissions(&fake_exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let os = if cfg!(target_os = "macos") {
        "Darwin"
    } else {
        "Linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    let uname_sm: &'static str = Box::leak(format!("{os} {arch}").into_boxed_str());
    install_real_shell_remote(&core, &remote_state, uname_sm);

    let env = crate::cli::Env {
        vars: BTreeMap::from([
            (
                "BACKLOT_STATE_DIR".into(),
                root.to_string_lossy().into_owned(),
            ),
            (
                "HC_SOCKET".into(),
                core.socket.to_string_lossy().into_owned(),
            ),
            (
                "BACKLOT_TEST_HUB_EXE".into(),
                fake_exe.to_string_lossy().into_owned(),
            ),
        ]),
    };

    // 1. CLI installs onto the machine and is idempotent on repeat.
    let out1 = crate::cli_testkit::run_no_role_ancestor(
        &["machine".into(), "install".into(), "host-b".into()],
        &env,
    )
    .expect("backlot machine install succeeds");
    assert!(out1.contains("installed "), "{out1}");
    assert!(
        crate::machine_backlot::read_install_stamp(&root, "host-b").is_some(),
        "stamp recorded"
    );
    let out2 = crate::cli_testkit::run_no_role_ancestor(
        &["machine".into(), "install".into(), "host-b".into()],
        &env,
    )
    .expect("second install is idempotent");
    assert!(out2.contains("already has matching"), "{out2}");

    // 2. Person-only across CLI gate, proc_guard, guard_rules, guard_shell, cline hook, skill & prompts,
    //    while Hollywood's CLI reference omits it.
    let mut role_vars = env.vars.clone();
    role_vars.insert("BACKLOT_ROLE".into(), "producer".into());
    role_vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    let role_env = crate::cli::Env { vars: role_vars };
    let role_err = crate::cli_testkit::run_no_role_ancestor(
        &["machine".into(), "install".into(), "host-b".into()],
        &role_env,
    )
    .unwrap_err();
    assert!(
        matches!(role_err, crate::cli::Fail::Refused(_)),
        "CLI refuses role env: {role_err:?}"
    );
    assert!(
        crate::proc_guard::check_segment_self_approval(
            &[
                "backlot".into(),
                "machine".into(),
                "install".into(),
                "host-b".into()
            ],
            Some("producer"),
        )
        .is_some(),
        "proc_guard refuses backlot machine install"
    );
    assert!(
        crate::guard_rules::refused_command(
            "backlot",
            &["machine".into(), "install".into(), "host-b".into()],
        )
        .is_some(),
        "guard_rules refuses backlot machine install"
    );
    assert!(
        crate::guard_shell::refused_command_line("backlot machine install host-b").is_some(),
        "guard_shell refuses backlot machine install"
    );
    let cline_script = crate::runners::cline_hook::script(&crate::runners::cline_hook::Spec {
        worktree: &root.to_string_lossy(),
        signals: &root.join("signals.jsonl"),
        allowed: &["backlot".into()],
        role: "actor-t1-c1",
    });
    let mut cline_cmd = Command::new("/bin/sh")
        .arg("-c")
        .arg(&cline_script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    cline_cmd
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"toolName":"run_commands","parameters":{"commands":["backlot machine install host-b"]}}"#)
        .unwrap();
    let cline_out = cline_cmd.wait_with_output().unwrap();
    let cline_stdout = String::from_utf8_lossy(&cline_out.stdout);
    assert!(
        cline_stdout.contains("\"cancel\":true"),
        "cline hook must deny machine install: {cline_stdout}"
    );
    assert!(
        crate::person_only::ENTRIES
            .iter()
            .any(|e| e.bullet.contains("backlot machine install <machine>")),
        "person_only.rs lists machine install"
    );
    assert!(
        crate::skill::SKILL.contains("backlot machine install <machine>"),
        "SKILL.md lists machine install"
    );
    assert!(
        !crate::hwcli::generate().contains("machine install"),
        "Hollywood CLI reference must stay without machine install"
    );
}

fn seed_stage_studio(dir: &Path, machine: Option<&str>) {
    use backlot_model::event::{
        ActorIdentity, Candidate, DesignGate, EventKind, RoleConfigs, StudioMode,
    };
    use backlot_model::{EventBy, NewEvent};

    std::fs::create_dir_all(dir.join("repo")).unwrap();
    let actor = ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    };
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme".into(),
        repo: dir.join("repo").to_string_lossy().into_owned(),
        members: Vec::new(),
        no_git: true,
        mode: StudioMode::Standard,
        roles: Box::new(RoleConfigs {
            producer: actor.clone(),
            director: actor.clone(),
            writer: actor.clone(),
            supervisor: None,
        }),
        candidates: vec![Candidate {
            name: "actor-a".into(),
            runner: actor.runner.clone(),
            runner_version: None,
            model: actor.model.clone(),
            effort: actor.effort.clone(),
            permission_profile: actor.permission_profile.clone(),
            tier: None,
            long_job: false,
        }],
        rework_cap: 2,
        stall_limit_s: 600,
        nudge_after_s: 180,
        escalate_after_s: 600,
        check_env: Vec::new(),
        checks: Vec::new(),
        task_budget_s: None,
        check_timeout_s: None,
        verify_auto_allow: false,
        readonly_roots: Vec::new(),
        limits: Default::default(),
        max_actors: backlot_model::event::default_max_actors(),
        push: Default::default(),
        design_gate: DesignGate::Off,
        machine: machine.map(String::from),
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    };
    for (role, kind) in [
        ("user", created),
        (
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "first".into(),
            },
        ),
        (
            "director",
            backlot_model::testkit::task_created("t1", "feature", 1),
        ),
    ] {
        crate::store::append(dir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: NewEvent::new(EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
}

async fn stage_on(core: &FakeHcCore, base: &Path) -> crate::daemon::Stage {
    let client = connect_fake(core, base).await;
    let mut stage = crate::daemon::Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage.exe_dir = base.join("exe").to_string_lossy().into_owned();
    stage.path_env = "/usr/bin:/bin".into();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage
}

fn empty_inventory() -> crate::daemon::Inventory {
    crate::daemon::Inventory {
        terms: Vec::new(),
        finished: Vec::new(),
        doing: std::collections::BTreeMap::new(),
        machines: Vec::new(),
    }
}

#[tokio::test]
async fn stage_mismatch_blocks_all_roles_and_raises_one_studio_attention() {
    let root = tmp("stage-mismatch");
    let dir = crate::store::studio_dir(&root, "acme");
    seed_stage_studio(&dir, Some("host-b"));

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let state = "/home/user/.local/state";
    let bin = crate::workareas::machine_bin_path(state);
    core.script_state_dir(state);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin.clone(), "--version".into()]),
        line: None,
        stdout: "backlot 0.3.0 (oldcommit000)\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });

    let mut stage = stage_on(&core, &root).await;
    let inv = empty_inventory();
    stage.tick(&inv).await.unwrap();
    stage.tick(&inv).await.unwrap();

    assert!(
        core.calls_to("terminal.run").is_empty(),
        "no role should launch when machine backlot mismatches: {:?}",
        core.calls_to("terminal.run")
    );
    let version_probes = core
        .execs()
        .into_iter()
        .filter(|e| e.argv == vec![bin.as_str(), "--version"])
        .count();
    assert_eq!(
        version_probes, 1,
        "running stage should cache handshake across roles and ticks"
    );

    let loaded = crate::store::load_state(&dir).unwrap();
    let open: Vec<_> = loaded.open_attention().collect();
    assert_eq!(open.len(), 1, "one studio attention raised: {open:?}");
    assert_eq!(open[0].reason, "machine backlot mismatch");
    assert!(open[0].needs_user, "needs_user set on mismatch attention");
    assert!(
        open[0].detail.contains("backlot 0.3.0 (oldcommit000)"),
        "detail names found version: {}",
        open[0].detail
    );
    assert!(
        open[0].detail.contains(&version_text()),
        "detail names expected version: {}",
        open[0].detail
    );
    assert!(
        open[0].detail.contains("backlot machine install host-b"),
        "detail names install command: {}",
        open[0].detail
    );
}

#[tokio::test]
async fn stage_clears_attention_and_launches_after_install_stamp_and_reconnect() {
    let root = tmp("stage-recover");
    let dir = crate::store::studio_dir(&root, "acme");
    seed_stage_studio(&dir, Some("host-b"));

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let state = "/home/user/.local/state";
    let bin = crate::workareas::machine_bin_path(state);
    core.script_state_dir(state);
    // First probe fails with missing binary (`once: true`); subsequent probes match hub.
    core.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin.clone(), "--version".into()]),
        line: None,
        require_input: false,
        kind: "spawn_failed".into(),
        message: "No such file or directory".into(),
        once: true,
    });
    core.script_backlot_match(state);

    let mut stage = stage_on(&core, &root).await;
    let inv = empty_inventory();
    stage.tick(&inv).await.unwrap();
    assert!(core.calls_to("terminal.run").is_empty());
    assert_eq!(
        crate::store::load_state(&dir)
            .unwrap()
            .open_attention()
            .count(),
        1
    );

    // Without install stamp, a second tick still uses cached Missing and does not probe.
    stage.tick(&inv).await.unwrap();
    assert!(core.calls_to("terminal.run").is_empty());

    // Simulate `backlot machine install host-b` touching the stamp.
    write_install_stamp(&root, "host-b");
    stage.tick(&inv).await.unwrap();

    let loaded = crate::store::load_state(&dir).unwrap();
    assert!(
        loaded.open_attention().next().is_none(),
        "matching handshake clears the open attention: {:?}",
        loaded.open_attention().collect::<Vec<_>>()
    );
    assert!(
        !core.calls_to("terminal.run").is_empty(),
        "roles launch once handshake matches"
    );

    // Reconnect scenario: a pre-existing mismatch attention clears on a fresh Stage
    // whose machine now matches.
    let root2 = tmp("stage-reconnect");
    let dir2 = crate::store::studio_dir(&root2, "acme");
    seed_stage_studio(&dir2, Some("host-b"));
    let core2 = FakeHcCore::spawn(root2.join("hc2.sock"), "core-a");
    core2.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin.clone(), "--version".into()]),
        line: None,
        stdout: "backlot 0.3.0 (old)\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: true,
    });
    core2.script_backlot_match(state);

    let mut stage1 = stage_on(&core2, &root2).await;
    stage1.tick(&inv).await.unwrap();
    assert!(core2.calls_to("terminal.run").is_empty());
    assert_eq!(
        crate::store::load_state(&dir2)
            .unwrap()
            .open_attention()
            .count(),
        1
    );

    let mut stage2 = stage_on(&core2, &root2).await;
    stage2.tick(&inv).await.unwrap();
    assert!(
        crate::store::load_state(&dir2)
            .unwrap()
            .open_attention()
            .next()
            .is_none(),
        "reconnected stage clears mismatch attention when machine matches"
    );
    assert!(
        !core2.calls_to("terminal.run").is_empty(),
        "reconnected stage launches roles on match"
    );
}

#[tokio::test]
async fn stage_unreachable_machine_pauses_without_work_area_or_version_attention() {
    let root = tmp("stage-unreachable");
    let dir = crate::store::studio_dir(&root, "acme");
    seed_stage_studio(&dir, Some("host-b"));

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: None,
        line: None,
        require_input: false,
        kind: "unavailable".into(),
        message: "machine is offline".into(),
        once: false,
    });

    let mut stage = stage_on(&core, &root).await;
    let inv = empty_inventory();
    stage.tick(&inv).await.unwrap();

    assert!(
        stage.is_machine_down(Some("host-b")),
        "unavailable handshake/probe marks host-b down"
    );
    let loaded = crate::store::load_state(&dir).unwrap();
    assert!(
        !loaded
            .open_attention()
            .any(|a| a.reason == crate::reasons::MACHINE_BACKLOT_VERSION),
        "unreachable machine must not raise mismatch attention: {:?}",
        loaded.attention
    );
    assert!(
        !loaded
            .open_attention()
            .any(|a| a.reason == crate::reasons::WORK_AREA_FAILED),
        "unreachable machine must not raise work area failed: {:?}",
        loaded.attention
    );
    assert!(core.calls_to("terminal.run").is_empty());

    // When only `--version` returns RPC `unavailable` (while state_dir works),
    // Stage marks host-b down, raises no version/work-area attention, and waits.
    let root2 = tmp("stage-unreachable-probe");
    let dir2 = crate::store::studio_dir(&root2, "acme");
    seed_stage_studio(&dir2, Some("host-b"));
    let core2 = FakeHcCore::spawn(root2.join("hc.sock"), "core-a");
    let state = "/home/user/.local/state";
    let bin = crate::workareas::machine_bin_path(state);
    core2.script_state_dir(state);
    core2.script_exec_error(ExecErrorScript {
        on: Some("host-b".into()),
        argv_prefix: Some(vec![bin, "--version".into()]),
        line: None,
        require_input: false,
        kind: "unavailable".into(),
        message: "probe unreachable".into(),
        once: false,
    });
    let mut stage2 = stage_on(&core2, &root2).await;
    stage2.tick(&inv).await.unwrap();
    assert!(stage2.is_machine_down(Some("host-b")));
    let loaded2 = crate::store::load_state(&dir2).unwrap();
    assert!(
        !loaded2
            .open_attention()
            .any(|a| a.reason == crate::reasons::MACHINE_BACKLOT_VERSION),
        "unreachable handshake must not raise mismatch attention: {:?}",
        loaded2.attention
    );
    assert!(
        core2.calls_to("terminal.run").is_empty(),
        "unreachable machine waits without launching"
    );
}
