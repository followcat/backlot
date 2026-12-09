//! `session id not found` fails an audit on a hub studio only: a machine
//! studio's roles never get a session id from the hub's discovery.
//! Neutral fixture names only: `acme-shop`, `alice`, `host-a`.

use std::fs;
use std::path::Path;

use backlot_model::EventBy;
use backlot_model::event::EventKind;
use backlot_model::state::{StudioState, TaskStatus};
use serde_json::Value;

use crate::cli_testkit::*;
use crate::store::{self, Pending};
use crate::supervisor_review_tests::{SUPERVISED_CAST, setup_studio_with_repo};
use crate::watch::SESSION_NOT_FOUND;

/// A supervised studio with t1 accepted and its audit t2 cast; when
/// `machine` is set, the ledger's `studio.created` names that machine.
fn audit_started(machine: Option<&str>) -> (Scratch, StudioState) {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let acc = fixture(&scratch, "acc.md", "# Acc\n");
    let rep = fixture(&scratch, "rep.md", "done\n");
    ok(
        &env,
        &format!("task new --title Foo --kind feature --acceptance-file {acc} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "feat1");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion ok --as director",
    );
    if let Some(m) = machine {
        name_machine(&sdir, m);
    }
    assert!(crate::supervisor_review::pass(&sdir, 10_000).unwrap());
    let st = store::load_state(&sdir).unwrap();
    assert_eq!(st.tasks["t2"].task_kind, "audit");
    assert_eq!(st.studio.as_ref().unwrap().machine.as_deref(), machine);

    // The audit actor's one-minute discovery window ran out.
    store::append(&sdir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: backlot_model::NewEvent::new(
                EventBy::role("stage"),
                EventKind::AttentionRaised {
                    role: "actor-t2-c1".into(),
                    reason: SESSION_NOT_FOUND.into(),
                    detail: "runner 'fake' gave no session id within 60s".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    crate::supervisor_review::pass(&sdir, 20_000).unwrap();
    (scratch, store::load_state(&sdir).unwrap())
}

/// Test fixture only: give the scratch ledger's `studio.created` a machine.
fn name_machine(sdir: &Path, machine: &str) {
    let path = sdir.join("events.jsonl");
    let text = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut first: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(first["kind"], "studio.created");
    first["machine"] = Value::String(machine.into());
    lines[0] = first.to_string();
    fs::write(&path, lines.join("\n") + "\n").unwrap();
}

#[test]
fn session_not_found_never_fails_a_machine_studio_audit() {
    let (_scratch, st) = audit_started(Some("host-b"));
    assert_eq!(
        st.tasks["t2"].casts.len(),
        1,
        "a machine role's missing session id must not retry the audit"
    );
    assert_eq!(st.tasks["t1"].status, TaskStatus::PendingSupervision);
}

#[test]
fn session_not_found_still_fails_a_hub_studio_audit() {
    let (_scratch, st) = audit_started(None);
    assert_eq!(
        st.tasks["t2"].casts.len(),
        2,
        "a hub role's missing session id still retries the audit"
    );
}
