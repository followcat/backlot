//! The studio mirror copies only the studio files a role is pointed at,
//! and never writes outside `<base>/studio/`.

use std::path::Path;

use crate::driver::LocalDriver;
use crate::studio_mirror::{StudioMirror, mirrorable};
use crate::test_support::TestDir;

#[test]
fn only_plain_paths_under_the_read_folders_are_mirrorable() {
    for ok in [
        "req/v1.md",
        "design/v2.md",
        "plan/acceptance.md",
        "tasks/t1/acceptance.md",
        "messages/3-ask.md",
        "reports/t1-1.md",
        "repo-notes.md",
    ] {
        assert!(mirrorable(ok), "{ok} should be mirrorable");
    }
    for bad in [
        "",
        "events.jsonl",
        "summary.json",
        "prompts/director.md",
        "messages",
        "/etc/passwd",
        "../events.jsonl",
        "messages/../events.jsonl",
        "./messages/3-ask.md",
        "messages/../../../home/user/.bashrc",
        "repo-notes.md/x",
    ] {
        assert!(!mirrorable(bad), "{bad} must not be mirrorable");
    }
}

#[test]
fn a_bad_path_is_refused_and_nothing_is_written() {
    let hub = TestDir::new("backlot-mirror-hub");
    let machine = TestDir::new("backlot-mirror-machine");
    std::fs::write(hub.join("events.jsonl"), "{}\n").unwrap();
    let driver = LocalDriver::new();
    let mirror = StudioMirror::new(&driver, machine.path());
    for rel in ["events.jsonl", "../escape.md", "/tmp/escape.md"] {
        let err = mirror.copy(&hub.join("events.jsonl"), rel).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{rel}");
    }
    assert!(!machine.join("studio").exists());
    assert!(!machine.join("escape.md").exists());
}

#[test]
fn a_symlinked_hub_file_is_never_mirrored() {
    let hub = TestDir::new("backlot-mirror-hub-link");
    let machine = TestDir::new("backlot-mirror-machine-link");
    std::fs::create_dir_all(hub.join("messages")).unwrap();
    std::fs::write(hub.join("secret.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(hub.join("secret.txt"), hub.join("messages/3-ask.md")).unwrap();
    let driver = LocalDriver::new();
    let mirror = StudioMirror::new(&driver, machine.path());
    let got = mirror
        .copy_if_present(&hub.join("messages/3-ask.md"), "messages/3-ask.md")
        .unwrap();
    assert_eq!(got, None);
    assert!(
        mirror
            .copy(&hub.join("messages/3-ask.md"), "messages/3-ask.md")
            .is_err()
    );
    assert!(!machine.join("studio/messages/3-ask.md").exists());
}

#[test]
fn a_named_studio_file_is_copied_to_the_same_relative_path() {
    let hub = TestDir::new("backlot-mirror-hub-ok");
    let machine = TestDir::new("backlot-mirror-machine-ok");
    std::fs::create_dir_all(hub.join("req")).unwrap();
    std::fs::write(hub.join("req/v1.md"), "the requirement").unwrap();
    let driver = LocalDriver::new();
    let mirror = StudioMirror::new(&driver, machine.path());
    let named = mirror.copy(&hub.join("req/v1.md"), "req/v1.md").unwrap();
    assert_eq!(Path::new(&named), machine.join("studio/req/v1.md"));
    assert_eq!(std::fs::read_to_string(&named).unwrap(), "the requirement");
}
