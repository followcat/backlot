//! End-to-end `pass` writes: an all-clear quiet ledger gains one
//! `studio.parked`, a disabled quiet window writes nothing, and new
//! work gains one `studio.unparked`.

use std::convert::Infallible;
use std::path::Path;

use super::park_auto_tests::{new_stage, quiet_stage};
use super::park_tests::resumable_studio_kind;
use super::*;
use crate::store::{self, Pending};
use crate::test_support::TestDir;
use backlot_model::NewEvent;
use backlot_model::event::*;

const STUDIO: &str = "acme-shop";

fn append_at(dir: &Path, role: &str, kind: EventKind, ts_ms: u64) -> u64 {
    store::append_at(dir, Some(ts_ms), |_, _, _| {
        Ok::<_, Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq
}

fn req_version(version: u32) -> EventKind {
    EventKind::ReqVersion {
        version,
        file: format!("req/v{version}.md"),
        summary: format!("requirement {version}"),
    }
}

fn seed_live_seats(dir: &Path) {
    append_at(dir, "user", resumable_studio_kind(), 1_000);
    append_at(dir, "user", req_version(1), 2_000);
    for (seq, role) in [(5_000_u64, "producer"), (6_000_u64, "director")] {
        append_at(
            dir,
            "stage",
            EventKind::RoleStarted {
                role: role.into(),
                terminal: Some(format!("bl-acme-shop-{role}")),
                actor: None,
                session_id: Some(format!("sess-{role}")),
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
            seq,
        );
    }
}

#[tokio::test]
async fn pass_appends_one_park_after_the_quiet_window_and_never_before() {
    let root = TestDir::new("backlot-park-pass");
    let dir = root.join("studio");
    seed_live_seats(&dir);
    let stage = new_stage().await;
    quiet_stage(&stage);
    let state = store::load_state(&dir).unwrap();

    assert!(
        !park::pass(&stage, STUDIO, &dir, &state, 301_999).unwrap(),
        "one ms before the threshold"
    );
    assert!(store::load_state(&dir).unwrap().parked.is_none());
    assert!(park::pass(&stage, STUDIO, &dir, &state, 302_000).unwrap());
    let parked = store::load_state(&dir).unwrap().parked.unwrap();
    assert_eq!(parked.by, "stage");
    assert_eq!(parked.quiet_since_ms, Some(2_000));
    // The boundary already passed: the same pass must not duplicate the event.
    assert!(!park::pass(&stage, STUDIO, &dir, &state, 302_000).unwrap());
    let (events, _) = store::load_events(&dir).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::StudioParked { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn pass_appends_one_unpark_when_new_work_arrives() {
    let root = TestDir::new("backlot-unpark-pass");
    let dir = root.join("studio");
    seed_live_seats(&dir);
    append_at(
        &dir,
        "stage",
        EventKind::StudioParked {
            quiet_since_ms: Some(2_000),
            reason: None,
        },
        302_000,
    );
    append_at(
        &dir,
        "director",
        EventKind::TaskCreated {
            task: "t1".into(),
            title: "title t1".into(),
            task_kind: "feature".into(),
            requirement_version: 1,
            acceptance: "plan/acceptance.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
        303_000,
    );
    let stage = new_stage().await;
    quiet_stage(&stage);
    let state = store::load_state(&dir).unwrap();
    assert!(park::pass(&stage, STUDIO, &dir, &state, 304_000).unwrap());
    assert!(store::load_state(&dir).unwrap().parked.is_none());
    assert!(!park::pass(&stage, STUDIO, &dir, &state, 304_000).unwrap());
    let (events, _) = store::load_events(&dir).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::StudioUnparked { .. }))
            .count(),
        1
    );
}
