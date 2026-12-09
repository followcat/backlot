//! Unit tests for `RecordingDriver`'s recorded file/home seam methods.

use std::path::PathBuf;

use crate::driver::{MachineDriver, shared_git};
use crate::test_support::TestDir;

use super::recorder::RecordingDriver;

#[test]
fn recording_driver_logs_and_forwards_home_link_and_dir_mode() {
    let dir = TestDir::new("backlot-driver-record");
    let fake_home = dir.path().join("fake-home");
    let src = dir.path().join("src.json");
    let dst = dir.path().join("nested").join("dst.json");
    let sub = dir.path().join("restricted");
    std::fs::create_dir_all(&sub).unwrap();

    let (driver, log) = RecordingDriver::new(shared_git());
    let driver = driver.with_home(&fake_home);

    assert_eq!(driver.home_dir().unwrap(), fake_home);
    assert!(!driver.link_file_if_exists(&src, &dst).unwrap());

    std::fs::write(&src, "{}").unwrap();
    assert!(driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "{}");

    std::fs::remove_file(&src).unwrap();
    assert!(!driver.link_file_if_exists(&src, &dst).unwrap());
    assert_eq!(
        std::fs::symlink_metadata(&dst).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );

    driver.set_dir_mode(&sub, 0o700).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    let entries = log.lock().unwrap().clone();
    assert_eq!(
        entries,
        vec![
            "home_dir".to_string(),
            format!("link_if_exists {} -> {}", src.display(), dst.display()),
            format!("link_if_exists {} -> {}", src.display(), dst.display()),
            format!("link_if_exists {} -> {}", src.display(), dst.display()),
            format!("set_dir_mode {} 0700", sub.display()),
        ]
    );
    // Unused import check guard on Windows/non-unix: ensure PathBuf stays used cleanly.
    assert_eq!(fake_home, PathBuf::from(fake_home.as_os_str()));

    // Without with_home, RecordingDriver logs and delegates to LocalDriver::home_dir.
    let (plain, plain_log) = RecordingDriver::new(shared_git());
    match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(expected) => assert_eq!(plain.home_dir().unwrap(), PathBuf::from(expected)),
        None => assert!(plain.home_dir().is_err()),
    }
    assert_eq!(*plain_log.lock().unwrap(), vec!["home_dir".to_string()]);
}
