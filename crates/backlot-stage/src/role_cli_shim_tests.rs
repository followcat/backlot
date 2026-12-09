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
