//! Parent-directory sync coverage for the shared fs helpers and the
//! call sites that must route through them.

use std::fs;
use std::io;
use std::path::Path;

use backlot_model::event::EventKind;
use backlot_model::testkit::studio_kind;
use backlot_model::{EventBy, NewEvent};

use crate::design_doc;
use crate::fsutil;
use crate::fsutil::test_support;
use crate::server_lock::{self, ServerPointer};
use crate::store::{self, Pending};
use crate::test_support::TestDir;

fn scratch() -> TestDir {
    TestDir::new("backlot-fsutil-test")
}

fn record(dir: &Path, kind: EventKind) {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role("stage"), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn role_started(n: u64) -> EventKind {
    EventKind::RoleStarted {
        role: format!("r{n}"),
        terminal: None,
        actor: None,
        session_id: None,
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

/// The helper itself syncs the containing directory after a rename.
#[test]
fn write_atomic_syncs_the_parent_after_rename() {
    let dir = scratch();
    let file = dir.join("design/current.md");
    let _hooks = test_support::install();

    fsutil::write_atomic(&file, b"v1").unwrap();

    assert!(
        test_support::parent_syncs()
            .iter()
            .any(|p| p == &dir.join("design")),
        "missing parent sync: {:?}",
        test_support::parent_syncs()
    );
    assert_eq!(fs::read(&file).unwrap(), b"v1");
}

/// A newly created directory tree syncs each new entry's parent.
#[test]
fn create_dir_all_synced_syncs_new_directory_entries() {
    let dir = scratch();
    let nested = dir.join("studios/acme-shop/messages");
    let _hooks = test_support::install();

    fsutil::create_dir_all_synced(&nested).unwrap();

    let syncs = test_support::parent_syncs();
    assert!(syncs.iter().any(|p| p == &dir.join("studios")), "{syncs:?}");
    assert!(
        syncs.iter().any(|p| p == &dir.join("studios/acme-shop")),
        "{syncs:?}"
    );
}

/// Atomic writes by the design layer go through the shared parent sync.
#[test]
fn design_doc_write_syncs_its_parent_after_rename() {
    let dir = scratch();
    let file = dir.join("design/v1.md");
    let _hooks = test_support::install();

    design_doc::atomic_write(&file, b"# v1\n").unwrap();

    assert!(
        test_support::parent_syncs()
            .iter()
            .any(|p| p == &dir.join("design")),
        "missing parent sync: {:?}",
        test_support::parent_syncs()
    );
}

/// The first ledger append syncs the new studio directory and the new
/// `events.jsonl` entry; later appends do not repeat those syncs.
#[test]
fn first_ledger_creation_syncs_directory_and_file_entries() {
    let base = scratch();
    let dir = base.join("studios/acme-shop");
    let _hooks = test_support::install();

    record(&dir, studio_kind());

    let syncs = test_support::parent_syncs();
    assert!(
        syncs.iter().any(|p| p == &base.join("studios")),
        "{syncs:?}"
    );
    assert!(syncs.iter().any(|p| p == &dir), "{syncs:?}");
    assert!(dir.join("events.jsonl").is_file());

    let first_count = syncs.len();
    record(&dir, role_started(1));
    assert_eq!(
        test_support::parent_syncs().len(),
        first_count,
        "an existing ledger append must not resync its directory"
    );
}

/// The server pointer replacement syncs its containing directory.
#[test]
fn server_pointer_write_syncs_its_parent() {
    let dir = scratch();
    let ptr = ServerPointer {
        version: 1,
        core_id: "core-a".into(),
        session: "session-a".into(),
        server_dir: "server".into(),
        adopted_ms: 0,
    };
    let _hooks = test_support::install();

    server_lock::write_pointer(&dir, &ptr).unwrap();

    assert!(
        test_support::parent_syncs()
            .iter()
            .any(|p| p.as_path() == dir.path()),
        "missing parent sync: {:?}",
        test_support::parent_syncs()
    );
}

/// A missing parent directory surfaces its open error.
#[test]
fn sync_parent_dir_returns_the_parent_open_error() {
    let dir = scratch();
    let missing = dir.join("missing/events.jsonl");

    let err = fsutil::sync_parent_dir(&missing).unwrap_err();

    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

/// An injected parent-open failure is returned rather than ignored.
#[test]
fn sync_parent_dir_returns_an_injected_parent_open_error() {
    let dir = scratch();
    let _hooks = test_support::install();
    test_support::fail_parent_open();

    let err = fsutil::sync_parent_dir(&dir.join("events.jsonl")).unwrap_err();

    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}

/// EINVAL/InvalidInput means the platform cannot fsync directories:
/// it is ignored, while every other sync error is returned.
#[test]
fn unsupported_directory_sync_is_the_only_ignored_error() {
    let dir = scratch();
    let file = dir.join("events.jsonl");
    let _hooks = test_support::install();
    test_support::fail_parent_sync(io::ErrorKind::InvalidInput);

    fsutil::write_atomic(&file, b"ok").unwrap();

    test_support::fail_parent_sync(io::ErrorKind::PermissionDenied);
    let err = fsutil::sync_parent_dir(&file).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}

#[cfg(unix)]
#[test]
fn write_atomic_mode_applies_the_requested_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch();
    let file = dir.join("private.json");

    fsutil::write_atomic_mode(&file, b"{}", 0o600).unwrap();

    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// L-04 regression: pre-existing `.tmp-<pid>-<n>` leftovers (e.g. after a
/// SIGKILL + PID reuse) are skipped on `AlreadyExists` instead of failing.
#[test]
fn write_atomic_mode_retries_past_existing_tmp_names() {
    let dir = scratch();
    let pid = std::process::id();
    // Pre-populate a small range of temp names around the current counter.
    let file = dir.join("target.json");
    // Probe one write to learn roughly where TMP_SEQ is, then collide the next few.
    fsutil::write_atomic(&file, b"seed").unwrap();
    let probe = fsutil::TMP_SEQ.load(std::sync::atomic::Ordering::Relaxed);
    for n in probe..probe + 8 {
        fs::write(dir.join(format!(".tmp-{pid}-{n}")), b"leftover").unwrap();
    }
    fsutil::write_atomic(&file, b"fresh").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"fresh");
}
