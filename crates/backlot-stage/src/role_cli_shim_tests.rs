//! A role's own `backlot` runs the program the stage chose for it, never
//! an older `backlot` that sits first on the machine's PATH.
//! Neutral fixture names only: `acme`, `alice`, `host-a`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use crate::guard::prepare_role_bin;
use crate::test_support::TestDir;

fn write_exec(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_machine_role_runs_the_installed_backlot_not_the_path_one() {
    let dir = TestDir::new("backlot-role-cli-shim");
    // The machine install's copy, and an older one the person left on PATH.
    let installed = dir.join("machine/remote/bin/backlot");
    let stale = dir.join("home/.local/bin/backlot");
    write_exec(&installed, "#!/bin/sh\necho \"installed:$*\"\n");
    write_exec(&stale, "#!/bin/sh\necho \"stale:$*\"\n");
    let role_dir = dir.join("machine/remote/acme/roles/producer");

    prepare_role_bin(
        &crate::driver::LocalDriver::new(),
        &role_dir,
        &installed.to_string_lossy(),
    )
    .unwrap();

    // The role's PATH: its own bin first, then the machine's.
    let path = format!(
        "{}:{}:/usr/bin:/bin",
        role_dir.join("bin").display(),
        stale.parent().unwrap().display()
    );
    let out = Command::new("/bin/sh")
        .args(["-c", "backlot tell director --text 'hi there'"])
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "installed:tell director --text hi there"
    );
    // It is the CLI, not a guard: guard-shim detection must not claim it.
    assert!(!crate::guard_prep::is_guard_shim_file(
        &role_dir.join("bin/backlot")
    ));
}

#[test]
fn prepare_role_bin_provisions_scratch_0700_and_apply_env_exports_role_scratch_dir() {
    use std::cell::RefMut;
    use std::collections::BTreeMap;
    use std::io;

    use crate::driver::{Fut, LocalDriver, MachineDriver, SendHandle};
    use crate::gitcmd::GitRun;
    use hc_proto::client::{CallError, Client};
    use hc_proto::terminal::{ReadResult, RunParams, RunResult, Terminal};
    use serde_json::Value;

    struct NoSetDirModeDriver(LocalDriver);
    impl MachineDriver for NoSetDirModeDriver {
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
        fn keys<'a>(
            &self,
            _: &'a Client,
            _: &str,
            _: &[&str],
        ) -> Fut<'a, Result<Value, CallError>> {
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
            false
        }
        fn git(&self) -> RefMut<'_, Box<GitRun<'static>>> {
            unimplemented!()
        }
        fn create_dir_all(&self, path: &Path) -> io::Result<()> {
            self.0.create_dir_all(path)
        }
        fn write_file(&self, path: &Path, body: &[u8]) -> io::Result<()> {
            self.0.write_file(path, body)
        }
        fn write_file_mode(&self, path: &Path, body: &[u8], mode: u32) -> io::Result<()> {
            self.0.write_file_mode(path, body, mode)
        }
        fn write_executable(&self, path: &Path, body: &str) -> io::Result<()> {
            self.0.write_executable(path, body)
        }
        fn read_file(&self, path: &Path) -> io::Result<String> {
            self.0.read_file(path)
        }
    }

    let dir = TestDir::new("backlot-role-scratch-prep");
    let exe = dir.join("backlot");
    write_exec(&exe, "#!/bin/sh\nexit 0\n");

    let role_local = dir.join("roles/actor-a");
    prepare_role_bin(&LocalDriver::new(), &role_local, &exe.to_string_lossy()).unwrap();
    let scratch_local = role_local.join("scratch");
    assert!(scratch_local.is_dir(), "scratch dir missing");
    assert_eq!(
        fs::metadata(&scratch_local).unwrap().permissions().mode() & 0o777,
        0o700,
        "scratch dir must be 0700"
    );

    let role_stub = dir.join("roles/actor-b");
    prepare_role_bin(
        &NoSetDirModeDriver(LocalDriver::new()),
        &role_stub,
        &exe.to_string_lossy(),
    )
    .expect("Unsupported set_dir_mode must not fail prepare_role_bin");
    assert!(role_stub.join("scratch").is_dir());

    let mut env = BTreeMap::new();
    crate::guard::apply_env(
        &mut env,
        &role_local,
        dir.path().to_str().unwrap(),
        "/usr/bin:/bin",
        None,
    );
    assert_eq!(
        env.get("ROLE_SCRATCH_DIR").map(String::as_str),
        Some(scratch_local.to_str().unwrap())
    );
    assert!(!env.contains_key("BACKLOT_SCRATCH_DIR"));
}
