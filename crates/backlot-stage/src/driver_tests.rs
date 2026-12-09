//! Unit tests for `MachineDriver` trait defaults, `LocalDriver`, and
//! `HcRemoteDriver` (`home_dir`, `link_file_if_exists`, `set_dir_mode`).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use hc_proto::exec::{ExecParams, ExecResult};

use super::*;
use crate::remote_git::{ExecBridge, ExecError, FileBridge};
use crate::test_support::TestDir;

struct BareDriver;

impl MachineDriver for BareDriver {
    fn run<'a>(&self, _: &'a Client, _: RunParams) -> Fut<'a, Result<RunResult, CallError>> {
        unimplemented!()
    }
    fn get<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<Terminal, CallError>> {
        unimplemented!()
    }
    fn kill<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<Terminal, CallError>> {
        unimplemented!()
    }
    fn rm<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn read<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<ReadResult, CallError>> {
        unimplemented!()
    }
    fn send<'a>(&self, _: &'a Client, _: &str, _: &str) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn send_handle(&self, _: &Client) -> SendHandle {
        unimplemented!()
    }
    fn keys<'a>(&self, _: &'a Client, _: &str, _: &[&str]) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn label<'a>(
        &self,
        _: &'a Client,
        _: &str,
        _: &BTreeMap<String, String>,
    ) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn keep<'a>(&self, _: &'a Client, _: &str, _: bool) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn supports(&self, _: &Client, _: &str) -> bool {
        unimplemented!()
    }
    fn git(&self) -> RefMut<'_, Box<GitRun<'static>>> {
        unimplemented!()
    }
    fn create_dir_all(&self, _: &Path) -> io::Result<()> {
        unimplemented!()
    }
    fn write_file(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        unimplemented!()
    }
    fn write_file_mode(&self, _: &Path, _: &[u8], _: u32) -> io::Result<()> {
        unimplemented!()
    }
    fn write_executable(&self, _: &Path, _: &str) -> io::Result<()> {
        unimplemented!()
    }
    fn read_file(&self, _: &Path) -> io::Result<String> {
        unimplemented!()
    }
}

fn unused_files_bridge() -> FileBridge {
    Arc::new(|_| Err(ExecError::Unsupported("unused in driver unit test".into())))
}

fn ok_exec_result(stdout: &str, code: i32) -> ExecResult {
    ExecResult {
        stdout: hc_proto::base64::encode(stdout.as_bytes()),
        stderr: String::new(),
        code: Some(code),
        signal: None,
        timed_out: false,
        truncated: false,
        ms: 0,
    }
}

fn scripted_remote(
    handler: impl Fn(ExecParams) -> Result<ExecResult, ExecError> + Send + Sync + 'static,
) -> HcRemoteDriver {
    let exec: ExecBridge = Arc::new(handler);
    HcRemoteDriver::with_bridges("host-a", shared_git(), exec, unused_files_bridge())
}

fn shell_running_remote(home: &Path) -> (HcRemoteDriver, Arc<Mutex<Vec<ExecParams>>>) {
    let home = home.to_path_buf();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_ref = Arc::clone(&seen);
    let driver = scripted_remote(move |params| {
        seen_ref.lock().unwrap().push(params.clone());
        let mut cmd = Command::new(&params.argv[0]);
        cmd.args(&params.argv[1..]).env("HOME", &home);
        let out = cmd.output().map_err(|e| ExecError::Rpc(e.to_string()))?;
        Ok(ExecResult {
            stdout: hc_proto::base64::encode(&out.stdout),
            stderr: hc_proto::base64::encode(&out.stderr),
            code: out.status.code(),
            signal: None,
            timed_out: false,
            truncated: false,
            ms: 0,
        })
    });
    (driver, seen)
}

#[test]
fn trait_defaults_return_unsupported() {
    let dir = TestDir::new("backlot-driver-defaults");
    let bare = BareDriver;
    assert_eq!(
        bare.home_dir().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        bare.link_file_if_exists(&dir.path().join("a"), &dir.path().join("b"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        bare.set_dir_mode(dir.path(), 0o700).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
}

#[test]
fn local_driver_home_from_env_handles_unset_empty_and_valid() {
    assert_eq!(
        home_from_env(None).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        home_from_env(Some(OsString::from(""))).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        home_from_env(Some(OsString::from("/home/user"))).unwrap(),
        PathBuf::from("/home/user")
    );

    let driver = LocalDriver::new();
    match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(expected) => assert_eq!(driver.home_dir().unwrap(), PathBuf::from(expected)),
        None => assert_eq!(
            driver.home_dir().unwrap_err().kind(),
            io::ErrorKind::NotFound
        ),
    }
}

#[test]
fn local_driver_link_file_if_exists_manages_links_and_stale_targets() {
    let dir = TestDir::new("backlot-driver-local-link");
    let driver = LocalDriver::new();
    let src = dir.path().join("src").join("auth.json");
    let src2 = dir.path().join("src").join("auth2.json");
    let dst = dir.path().join("deep").join("dir").join("auth.json");

    // Missing source -> false, no dangling target created.
    assert!(!driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(
        std::fs::symlink_metadata(&dst).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    // Existing source -> creates parent dir and links target.
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, "{\"token\":\"a\"}").unwrap();
    assert!(driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "{\"token\":\"a\"}");

    // Replaces existing target symlink when relinked to another file.
    std::fs::write(&src2, "{\"token\":\"b\"}").unwrap();
    assert!(driver.link_file_if_exists(&src2, &dst).unwrap());
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "{\"token\":\"b\"}");

    // Missing source clears an existing stale link without error.
    std::fs::remove_file(&src).unwrap();
    assert!(!driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(
        std::fs::symlink_metadata(&dst).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    // Dangling source symlink is treated as non-existent and cleans stale target.
    #[cfg(unix)]
    {
        let broken_src = dir.path().join("broken-src.json");
        std::os::unix::fs::symlink(dir.path().join("missing-target"), &broken_src).unwrap();
        assert!(driver.link_file_if_exists(&src2, &dst).unwrap());
        assert!(!driver.link_file_if_exists(&broken_src, &dst).unwrap());
        assert_eq!(
            std::fs::symlink_metadata(&dst).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}

#[cfg(unix)]
#[test]
fn local_driver_link_file_if_exists_propagates_permission_denied() {
    use std::os::unix::fs::PermissionsExt;

    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let dir = TestDir::new("backlot-driver-perm");
    let locked_parent = dir.path().join("locked");
    std::fs::create_dir_all(&locked_parent).unwrap();
    let src = locked_parent.join("auth.json");
    std::fs::write(&src, "{}").unwrap();
    std::fs::set_permissions(&locked_parent, std::fs::Permissions::from_mode(0o000)).unwrap();

    let driver = LocalDriver::new();
    let dst = dir.path().join("dst.json");
    std::fs::write(&dst, "keep").unwrap();
    let err = driver.link_file_if_exists(&src, &dst).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "keep");

    std::fs::set_permissions(&locked_parent, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn local_driver_set_dir_mode_applies_permissions_and_reports_missing() {
    let dir = TestDir::new("backlot-driver-chmod");
    let sub = dir.path().join("secret-dir");
    std::fs::create_dir_all(&sub).unwrap();
    let driver = LocalDriver::new();

    driver.set_dir_mode(&sub, 0o700).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
            0o700
        );
        driver.set_dir_mode(&sub, 0o755).unwrap();
        assert_eq!(
            std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    assert_eq!(
        driver
            .set_dir_mode(&dir.path().join("missing"), 0o700)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn remote_driver_home_dir_validates_argv_and_handles_errors() {
    let dir = TestDir::new("backlot-driver-remote-home");
    let fake_home = dir.path().join("home with space");
    std::fs::create_dir_all(&fake_home).unwrap();
    let (driver, seen) = shell_running_remote(&fake_home);

    assert_eq!(driver.home_dir().unwrap(), fake_home);
    let recorded = seen.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].on.as_deref(), Some("host-a"));
    assert_eq!(recorded[0].argv, vec!["sh", "-c", r#"printf %s "$HOME""#]);

    let empty = scripted_remote(|_| Ok(ok_exec_result("", 0)));
    assert_eq!(
        empty.home_dir().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    let failed = scripted_remote(|_| Ok(ok_exec_result("/home/user", 1)));
    assert!(failed.home_dir().is_err());

    let timed_out = scripted_remote(|_| {
        let mut r = ok_exec_result("/home/user", 0);
        r.timed_out = true;
        Ok(r)
    });
    assert!(timed_out.home_dir().is_err());

    let truncated = scripted_remote(|_| {
        let mut r = ok_exec_result("/home/user", 0);
        r.truncated = true;
        Ok(r)
    });
    assert!(truncated.home_dir().is_err());

    let rpc_err = scripted_remote(|_| Err(ExecError::Rpc("rpc fail".into())));
    assert!(rpc_err.home_dir().is_err());
}

#[cfg(unix)]
#[test]
fn remote_driver_link_file_if_exists_runs_quoted_shell_and_checks_errors() {
    let dir = TestDir::new("backlot-driver-remote-link");
    let (driver, seen) = shell_running_remote(dir.path());
    let src = dir.path().join("src 'dir'").join("model's file.json");
    let dst = dir
        .path()
        .join("dst 'dir'")
        .join("nested dir")
        .join("out's.json");

    assert!(!driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(
        std::fs::symlink_metadata(&dst).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, "payload").unwrap();
    assert!(driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "payload");

    // Removing source cleans up stale target symlink cleanly.
    std::fs::remove_file(&src).unwrap();
    assert!(!driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(
        std::fs::symlink_metadata(&dst).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    let recorded = seen.lock().unwrap();
    assert!(recorded.iter().all(|p| p.on.as_deref() == Some("host-a")));
    assert!(
        recorded
            .iter()
            .all(|p| p.argv[0] == "sh" && p.argv[1] == "-c")
    );

    let bad_stdout = scripted_remote(|_| Ok(ok_exec_result("maybe", 0)));
    assert_eq!(
        bad_stdout
            .link_file_if_exists(&src, &dst)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );

    let failed = scripted_remote(|_| Ok(ok_exec_result("0", 1)));
    assert!(failed.link_file_if_exists(&src, &dst).is_err());
}

#[cfg(unix)]
#[test]
fn remote_driver_set_dir_mode_executes_octal_chmod() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new("backlot-driver-remote-chmod");
    let sub = dir.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let (driver, seen) = shell_running_remote(dir.path());

    driver.set_dir_mode(&sub, 0o700).unwrap();
    assert_eq!(
        std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let recorded = seen.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].on.as_deref(), Some("host-a"));
    assert_eq!(
        recorded[0].argv,
        vec!["chmod", "700", &sub.to_string_lossy()]
    );
}
