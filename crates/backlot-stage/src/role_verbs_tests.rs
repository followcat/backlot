//! B4 slice 5b: the rest of a role's verbs travel through its documents.
//!
//! Every verb a machine role's prompt tells it to run — except `ask --run`
//! (slice 7) — is carried as a [`RoleAction`], built on the role side and
//! executed on the hub through the same code path the local verb uses. These
//! tests post the action the role would build, drain the hub, and check the
//! ledger, the answer and the staged files. A parity test runs each verb both
//! through the local `cli::run` and as a token role on two identical studios
//! and asserts the appended event kinds and payloads match, except `by.via`.
//! The refusals test proves a verb a role may not run is refused with the same
//! wording and posts nothing.
//!
//! The harness (the fake core, the seeded studio, the drain helpers) is the
//! slice-5 one in `role_docs_tests`; those helpers are `pub(crate)`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::design::DesignSlot;
use backlot_model::event::{ApprovalDecision, EventKind, PERMISSION_PROMPT, PlanKind, Priority};
use backlot_model::role_wire::{RoleAction, RoleBody, role_req_doc};

use crate::cli::Env;
use crate::role_docs::RoleDocs;
use crate::role_docs_tests::{post_drain_answer, role_env, seed, stage_for, tmp};
use crate::server_fake_core::FakeHcCore;

// ---------------------------------------------------------------------
// Opening design: a producer opens a round, writes the summary, and the
// hub's `design show --json` reads the entry the machine file held.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_producer_token_opens_writes_and_reads_the_design() {
    let root = tmp("design");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "producer").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "producer", "bl-acme-producer", 1)
        .unwrap();

    // `design open` on the current requirement version (v1).
    let opened = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::DesignOpen {
            req: None,
            suggest_skip: false,
            reason: None,
        },
    )
    .await
    .expect("design open answered ok");
    assert!(opened.contains("design.opened"), "{opened}");

    // The round needs a proposal (writer) and a buildability (director) before
    // the producer's summary; each is carried as its own token request.
    for (role, slot) in [
        ("writer", DesignSlot::Proposal),
        ("director", DesignSlot::Buildability),
    ] {
        let mut docs = RoleDocs::load(&dir);
        let (_r1, t1) = docs
            .issue("acme", role, &format!("bl-acme-{role}"), 2)
            .unwrap();
        let stage = stage_for(&core, &root, &dir, role).await;
        post_drain_answer(
            &core,
            &stage,
            &dir,
            &mut docs,
            &t1,
            RoleAction::DesignWrite {
                slot,
                refs: Vec::new(),
                questions: Vec::new(),
                body: RoleBody::named(format!("{role} body\n"), "entry.md"),
                files: BTreeMap::new(),
            },
        )
        .await
        .unwrap_or_else(|e| panic!("{role} {slot:?}: {}", e.message()));
    }

    // `design write --slot summary --file <f>`: the body is the machine file.
    let summary = "The plan holds.\n";
    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::DesignWrite {
            slot: DesignSlot::Summary,
            refs: Vec::new(),
            questions: Vec::new(),
            body: RoleBody::named(summary, "summary.md"),
            files: BTreeMap::new(),
        },
    )
    .await
    .expect("design summary answered ok");

    // `design show --json` prints the hub's design, and the entry file is the
    // machine file's content.
    let shown = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::DesignShow {
            version: None,
            round: None,
            json: true,
        },
    )
    .await
    .expect("design show answered ok");
    let parsed: serde_json::Value =
        serde_json::from_str(&shown).expect("design show --json is JSON");
    assert_eq!(parsed["version"], 1, "{shown}");

    // The ledger has the design events under the producer, via doc.
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let opened_ev = events
        .iter()
        .find(|e| matches!(e.kind, EventKind::DesignOpened { .. }))
        .expect("a design.opened");
    assert_eq!(opened_ev.by.role, "producer");
    assert_eq!(opened_ev.by.via.as_deref(), Some("doc"));
    let entry = events
        .iter()
        .find(|e| {
            matches!(
                &e.kind,
                EventKind::DesignEntry {
                    slot: DesignSlot::Summary,
                    ..
                }
            )
        })
        .expect("a summary design.entry");
    assert_eq!(entry.by.role, "producer");
    assert_eq!(entry.by.via.as_deref(), Some("doc"));

    // The design entry file is the machine file's content.
    let EventKind::DesignEntry { file, .. } = &entry.kind else {
        unreachable!()
    };
    let written = std::fs::read_to_string(dir.join(file)).unwrap();
    assert_eq!(written, summary, "the entry file is the machine body");
}

// ---------------------------------------------------------------------
// Halt and resume: a director's halt records the stop; resume lifts it.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_director_token_halts_and_resumes() {
    let root = tmp("halt");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();

    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Halt {
            reason: "wrong base".into(),
        },
    )
    .await
    .expect("halt answered ok");

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let halt = events
        .iter()
        .find(|e| matches!(&e.kind, EventKind::StudioHalted { reason } if reason == "wrong base"))
        .expect("a studio.halted");
    assert_eq!(halt.by.role, "director");
    assert_eq!(halt.by.via.as_deref(), Some("doc"));

    // `resume --note … --false-positive` lifts it.
    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Resume {
            note: Some("rebased".into()),
            false_positive: true,
        },
    )
    .await
    .expect("resume answered ok");

    let state = crate::store::load_state(&dir).unwrap();
    assert!(state.halted.is_none(), "the halt is lifted");
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let resumed = events
        .iter()
        .find(|e| {
            matches!(
                &e.kind,
                EventKind::StudioResumed {
                    false_positive: true,
                    ..
                }
            )
        })
        .expect("a studio.resumed (false positive)");
    assert_eq!(resumed.by.role, "director");
    assert_eq!(resumed.by.via.as_deref(), Some("doc"));
}

// ---------------------------------------------------------------------
// Decisions: `decide … --notify writer,director` records the decision and
// queues the notices.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_producer_token_decide_records_and_notifies() {
    let root = tmp("decide");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "producer").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "producer", "bl-acme-producer", 1)
        .unwrap();

    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Decide {
            id: "AD-1".into(),
            body: "Use SQLite.\n".into(),
            supersedes: None,
            notify: Some("writer,director".into()),
        },
    )
    .await
    .expect("decide answered ok");

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let decision: Vec<&str> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::MessageQueued {
                to,
                purpose: Some(purpose),
                ..
            } if purpose == "decision" => Some(to.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(decision, vec!["writer", "director"], "the notices queue");
    let decided = events
        .iter()
        .find(|e| {
            matches!(&e.kind, EventKind::MessageQueued { purpose: Some(p), .. } if p == "decision")
        })
        .unwrap();
    assert_eq!(decided.by.role, "producer");
    assert_eq!(decided.by.via.as_deref(), Some("doc"));
}

// ---------------------------------------------------------------------
// Parity: each carried verb appends the same events locally and via doc.
// ---------------------------------------------------------------------

/// Two identical seeded studios: one for the local `cli::run`, one for the
/// token role.
fn parity_pair(
    role: &str,
) -> (
    crate::test_support::TestDir,
    PathBuf,
    crate::test_support::TestDir,
    PathBuf,
) {
    let root_l = tmp(&format!("parity-local-{role}"));
    let dir_l = crate::store::studio_dir(&root_l, "acme");
    seed(&dir_l);
    let root_t = tmp(&format!("parity-doc-{role}"));
    let dir_t = crate::store::studio_dir(&root_t, "acme");
    seed(&dir_t);
    (root_l, dir_l, root_t, dir_t)
}

/// The events appended after `from` as `(kind tag, payload)`; the payload is
/// the event's `kind` object, which is what parity compares (never `by`).
///
/// The recorded `file` is compared in full: a carried body stages on the hub
/// under the source file's basename, so `copy_to` records the same leaf the
/// local verb records — including a `.md` source keeping its `.md`.
fn appended(dir: &Path, from: usize) -> Vec<(String, serde_json::Value)> {
    let (events, _) = crate::store::load_events(dir).unwrap();
    events
        .iter()
        .skip(from)
        .map(|e| {
            let v = serde_json::to_value(&e.kind).unwrap();
            let kind = v
                .get("kind")
                .and_then(|k| k.as_str())
                .unwrap_or_default()
                .to_string();
            (kind, v)
        })
        .collect()
}

/// A local env that pins the studio base and the role, exactly as a role
/// terminal does.
fn local_env(root: &Path, role: &str) -> Env {
    Env {
        vars: BTreeMap::from([
            (
                "BACKLOT_STATE_DIR".into(),
                root.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".into(), "acme".into()),
            ("BACKLOT_ROLE".into(), role.into()),
            ("BACKLOT_TASK".into(), "t1".into()),
        ]),
    }
}

/// Run `argv` both as the local CLI and as the token role, then assert the
/// appended kinds and payloads match, except `by.via` (local none, doc "doc").
///
/// `cli::run` builds its own current-thread runtime for `state_dir_sync`, so
/// it cannot run inside an async test — this helper is synchronous and drives
/// the token side on its own runtime.
fn parity(role: &str, argv: &[&str]) {
    let (root_l, dir_l, root_t, dir_t) = parity_pair(role);

    // Local: the ordinary `cli::run` for that role terminal.
    let local_argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let before_l = crate::store::load_events(&dir_l).unwrap().0.len();
    crate::cli_testkit::run_no_role_ancestor(&local_argv, &local_env(&root_l, role))
        .unwrap_or_else(|e| panic!("local {argv:?}: {}", e.message()));
    let local = appended(&dir_l, before_l);

    // Token: the request the role builds from the same argv, drained by the hub.
    let (common, cmd) = crate::args::parse(&local_argv).unwrap();
    let env_t = local_env(&root_t, role);
    let task = common
        .task
        .clone()
        .or_else(|| env_t.get("BACKLOT_TASK").map(String::from));
    let action = crate::role_map::to_action(&cmd, task)
        .unwrap_or_else(|e| panic!("to_action {argv:?}: {}", e.message()));
    let core = FakeHcCore::spawn(root_t.join("hc.sock"), "core-a");
    let before_t = crate::store::load_events(&dir_t).unwrap().0.len();
    crate::link::runtime().unwrap().block_on(async {
        let stage = stage_for(&core, &root_t, &dir_t, role).await;
        let mut docs = RoleDocs::load(&dir_t);
        let (_rid, token) = docs
            .issue("acme", role, &format!("bl-acme-{role}"), 1)
            .unwrap();
        post_drain_answer(&core, &stage, &dir_t, &mut docs, &token, action)
            .await
            .unwrap_or_else(|e| panic!("token {argv:?}: {}", e.message()));
    });
    let via_doc = appended(&dir_t, before_t);

    assert!(
        !local.is_empty(),
        "{role} {argv:?}: the local verb appended nothing"
    );
    assert_eq!(
        local, via_doc,
        "{role} {argv:?}: the same events locally and via doc"
    );

    // `by`: the role on each side; `via` doc only on the token side.
    let (events_t, _) = crate::store::load_events(&dir_t).unwrap();
    for e in events_t.iter().skip(before_t) {
        assert_eq!(e.by.role, role);
        assert_eq!(e.by.via.as_deref(), Some("doc"), "{argv:?}");
    }
    let (events_l, _) = crate::store::load_events(&dir_l).unwrap();
    for e in events_l.iter().skip(before_l) {
        assert_eq!(e.by.role, role);
        assert_eq!(e.by.via, None, "{argv:?}");
    }
}

#[test]
fn role_map_forwards_review_follow_ups_as_a_named_body() {
    let root = tmp("follow-ups-wire");
    let body = input(&root, "follow-ups.json", "[{\"id\":\"fu-a\"}]");
    let argv = [
        "review",
        "--task",
        "t1",
        "--delivery",
        "1",
        "--verdict",
        "accepted",
        "--conclusion",
        "good",
        "--follow-ups",
        body.as_str(),
    ]
    .map(String::from);
    let (_, cmd) = crate::args::parse(&argv).unwrap();
    let action = crate::role_map::to_action(&cmd, Some("t1".into())).unwrap();
    let value = serde_json::to_value(&action).unwrap();
    match serde_json::from_value::<RoleAction>(value.clone()).unwrap() {
        RoleAction::Review { follow_ups, .. } => {
            let carried = follow_ups.expect("the follow-ups body rides the wire");
            assert_eq!(carried.text(), std::fs::read_to_string(&body).unwrap());
            assert!(carried.name().is_some());
        }
        other => panic!("{other:?}"),
    }
    let mut without = value;
    without.as_object_mut().unwrap().remove("follow_ups");
    let parsed: RoleAction = serde_json::from_value(without).unwrap();
    assert!(matches!(
        parsed,
        RoleAction::Review {
            follow_ups: None,
            ..
        }
    ));
}

/// A file on the "machine" both sides read: the local CLI and `to_action`
/// take the same absolute path.
fn input(root: &Path, name: &str, body: &str) -> String {
    let path = root.join(name);
    std::fs::write(&path, body).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn parity_halt_resume_priority_plan_request_revise_publish_dispatch_decide() {
    // Every single-step verb that appends without needing a prior design
    // round, the same argv run both ways.
    let root_in = tmp("parity-inputs");
    let f = input(&root_in, "body.md", "the body\n");

    let cases: &[(&str, &[&str])] = &[
        ("director", &["halt", "--reason", "wrong base"]),
        ("director", &["priority", "--task", "t1", "--level", "high"]),
        ("producer", &["plan", "request"]),
        (
            "producer",
            &["req", "revise", "--file", f.as_str(), "--summary", "second"],
        ),
        (
            "writer",
            &["plan", "publish", "--kind", "plan", "--file", f.as_str()],
        ),
        ("producer", &["dispatch", "--file", f.as_str()]),
        (
            "producer",
            &[
                "decide",
                "--id",
                "AD-1",
                "--file",
                f.as_str(),
                "--notify",
                "writer,director",
            ],
        ),
        ("producer", &["design", "open"]),
        (
            "director",
            &[
                "repo-note",
                "propose",
                "--id",
                "build-cmd",
                "--text",
                "run the farm first",
                "--why",
                "seen failing",
            ],
        ),
        // File-copying verbs: the recorded `file` must keep the source leaf.
        (
            "actor-t1-c1",
            &["deliver", "--report", f.as_str(), "--commits", "a..b"],
        ),
        ("actor-t1-c1", &["tell", "director", "--file", f.as_str()]),
        ("actor-t1-c1", &["ask", "--file", f.as_str()]),
        (
            "director",
            &["report", "--node", "integration", "--file", f.as_str()],
        ),
    ];
    for (role, argv) in cases {
        parity(role, argv);
    }
}

#[test]
fn parity_task_new_acceptance_keeps_the_source_name() {
    // `task new --acceptance-file` copies the file under `plan/<seq>-<id>-acceptance-<leaf>`.
    let root_in = tmp("parity-tasknew-in");
    let f = input(&root_in, "acme-acceptance.md", "1. done\n");
    parity(
        "director",
        &[
            "task",
            "new",
            "--title",
            "second",
            "--kind",
            "feature",
            "--acceptance-file",
            f.as_str(),
        ],
    );
}

#[test]
fn parity_a_text_body_keeps_the_local_staged_name() {
    // `--text` carries no name. The local CLI materializes it to
    // `backlot-body-<pid>-<n>.txt` before the builder copies it; the hub must
    // stage it under that same scheme — not the old `backlot-req-…txt`. The
    // `<n>` counter is per-stage, so the leaf cannot be byte-identical across
    // two runs; this asserts the recorded `file` is a local `backlot-body-…txt`
    // leaf, proving the no-name case stages under the local name.
    let (root_l, dir_l, root_t, dir_t) = parity_pair("text-name");

    let local_argv: Vec<String> = ["tell", "director", "--text", "a short note"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let before_l = crate::store::load_events(&dir_l).unwrap().0.len();
    crate::cli_testkit::run_no_role_ancestor(&local_argv, &local_env(&root_l, "actor-t1-c1"))
        .expect("local tell");
    let local = appended(&dir_l, before_l);

    let (common, cmd) = crate::args::parse(&local_argv).unwrap();
    let env_t = local_env(&root_t, "actor-t1-c1");
    let task = common
        .task
        .clone()
        .or_else(|| env_t.get("BACKLOT_TASK").map(String::from));
    let action = crate::role_map::to_action(&cmd, task).unwrap();
    let core = FakeHcCore::spawn(root_t.join("hc.sock"), "core-a");
    let before_t = crate::store::load_events(&dir_t).unwrap().0.len();
    crate::link::runtime().unwrap().block_on(async {
        let stage = stage_for(&core, &root_t, &dir_t, "actor-t1-c1").await;
        let mut docs = RoleDocs::load(&dir_t);
        let (_rid, token) = docs
            .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
            .unwrap();
        post_drain_answer(&core, &stage, &dir_t, &mut docs, &token, action)
            .await
            .expect("token tell");
    });
    let via_doc = appended(&dir_t, before_t);

    let leaf = |v: &serde_json::Value| -> String {
        v.get("file")
            .and_then(|f| f.as_str())
            .and_then(|f| f.rsplit('/').next())
            .unwrap_or_default()
            .to_string()
    };
    let local_leaf = leaf(&local[0].1);
    let doc_leaf = leaf(&via_doc[0].1);
    // `messages/<seq>-<leaf>`: the recorded name is the `<seq>-` prefix plus
    // the staged body name.
    assert!(
        local_leaf.contains("backlot-body-") && local_leaf.ends_with(".txt"),
        "local name carries the staged body name: {local_leaf}"
    );
    assert!(
        doc_leaf.contains("backlot-body-") && doc_leaf.ends_with(".txt"),
        "the hub stages a no-name body under the local name: {doc_leaf}"
    );
    assert!(
        !doc_leaf.contains("backlot-req-"),
        "not the old staged-content name: {doc_leaf}"
    );
}

/// The recorded `file` leaf (or `report` leaf for a delivery) of the newest
/// event of `kind`.
fn recorded_leaf(dir: &Path, kind: &str) -> String {
    let (events, _) = crate::store::load_events(dir).unwrap();
    let ev = events
        .iter()
        .rev()
        .find(|e| {
            serde_json::to_value(&e.kind)
                .ok()
                .and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(String::from))
                .as_deref()
                == Some(kind)
        })
        .unwrap_or_else(|| panic!("no {kind} event"));
    let v = serde_json::to_value(&ev.kind).unwrap();
    v.get("file")
        .or_else(|| v.get("report"))
        .and_then(|f| f.as_str())
        .map(|f| f.rsplit('/').next().unwrap_or_default().to_string())
        .unwrap_or_default()
}

/// A token role's `plan publish` records the source leaf, with its `.md`.
#[tokio::test]
async fn a_token_plan_publish_records_the_source_name_with_its_extension() {
    let root = tmp("plan-name");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "writer").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs.issue("acme", "writer", "bl-acme-writer", 1).unwrap();

    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::PlanPublish {
            plan_kind: PlanKind::Plan,
            body: RoleBody::named("the plan\n", "acme-v2-plan.md"),
        },
    )
    .await
    .expect("plan publish answered ok");

    let leaf = recorded_leaf(&dir, "plan.published");
    assert!(
        leaf.ends_with("-acme-v2-plan.md"),
        "the source name and its .md survive: {leaf}"
    );
    assert!(
        !leaf.contains("backlot-req-"),
        "not the staged name: {leaf}"
    );
}

/// A token role's `deliver --report` records the report leaf with its `.md`.
#[tokio::test]
async fn a_token_deliver_report_records_the_source_name_with_its_extension() {
    let root = tmp("deliver-name");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "actor-t1-c1").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Deliver {
            task: Some("t1".into()),
            commits: Some("a..b".into()),
            report: RoleBody::named("# delivery\n", "acme-fix-report.md"),
            checks: Vec::new(),
            usage: None,
        },
    )
    .await
    .expect("deliver answered ok");

    let leaf = recorded_leaf(&dir, "task.delivered");
    assert!(
        leaf.ends_with("-acme-fix-report.md"),
        "the report name and its .md survive: {leaf}"
    );
    assert!(
        !leaf.contains("backlot-req-"),
        "not the staged name: {leaf}"
    );
}

/// A hand-built request naming `../x` is refused on the hub before anything is
/// staged. The role side checks the name too; this proves the hub does not
/// trust the request body.
#[tokio::test]
async fn the_hub_refuses_a_crafted_body_name() {
    let root = tmp("crafted-name");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "writer").await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs.issue("acme", "writer", "bl-acme-writer", 1).unwrap();

    // Post the request by hand, signed with the writer's token but bypassing
    // the role-side name check, as a crafted envelope would carry it.
    let link = crate::role_docs_tests::link(&core, &token).await;
    let action = RoleAction::PlanPublish {
        plan_kind: PlanKind::Plan,
        body: RoleBody::named("evil\n", "../x"),
    };
    let envelope = link
        .sign("crafted-1", crate::live::now_ms(), &action)
        .unwrap();
    link.append(&envelope).await.unwrap();
    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", crate::live::now_ms())
        .await
        .unwrap();

    // The request is answered with a name-validation error (passing MAC
    // verification first), and nothing was appended or written outside the
    // studio.
    let (_, ack_val) = core
        .doc_named(&backlot_model::role_wire::role_ack_doc(&rid))
        .unwrap();
    let acks: backlot_model::role_wire::RoleAckDoc = serde_json::from_value(ack_val).unwrap();
    let ack = acks.acks.iter().find(|a| a.req_id == "crafted-1").unwrap();
    assert!(!ack.ok);
    assert_ne!(
        ack.error.as_deref(),
        Some(crate::role_consume::AUTH_REFUSED)
    );
    let (events, _) = crate::store::load_events(&dir).unwrap();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, EventKind::PlanPublished { .. })),
        "a crafted name appends nothing"
    );
    assert!(!dir.join("..").join("x").exists(), "nothing escapes");
}

#[test]
fn parity_design_open_then_write_then_note() {
    // A design round by its roles: the same script both ways. Each step is
    // compared after it lands, so the phase progression is the local one.
    let (root_l, dir_l, root_t, dir_t) = parity_pair("design-script");
    let f = input(&root_t, "proposal.md", "Proposal body.\n");

    let steps: &[(&str, &[&str])] = &[
        ("producer", &["design", "open"]),
        (
            "writer",
            &[
                "design",
                "write",
                "--slot",
                "proposal",
                "--file",
                f.as_str(),
            ],
        ),
        (
            "director",
            &[
                "design",
                "write",
                "--slot",
                "buildability",
                "--file",
                f.as_str(),
            ],
        ),
        (
            "producer",
            &["design", "write", "--slot", "summary", "--file", f.as_str()],
        ),
        (
            "producer",
            &["design", "note", "--from", "user", "--file", f.as_str()],
        ),
    ];

    let core = FakeHcCore::spawn(root_t.join("hc.sock"), "core-a");
    for (role, argv) in steps {
        let local_argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
        let before_l = crate::store::load_events(&dir_l).unwrap().0.len();
        crate::cli_testkit::run_no_role_ancestor(&local_argv, &local_env(&root_l, role))
            .unwrap_or_else(|e| panic!("local {argv:?}: {}", e.message()));
        let local = appended(&dir_l, before_l);

        let (common, cmd) = crate::args::parse(&local_argv).unwrap();
        let env_t = local_env(&root_t, role);
        let task = common
            .task
            .clone()
            .or_else(|| env_t.get("BACKLOT_TASK").map(String::from));
        let action = crate::role_map::to_action(&cmd, task).unwrap();
        let before_t = crate::store::load_events(&dir_t).unwrap().0.len();
        crate::link::runtime().unwrap().block_on(async {
            let stage = stage_for(&core, &root_t, &dir_t, role).await;
            let mut docs = RoleDocs::load(&dir_t);
            let (_rid, token) = docs
                .issue("acme", role, &format!("bl-acme-{role}"), 1)
                .unwrap();
            post_drain_answer(&core, &stage, &dir_t, &mut docs, &token, action)
                .await
                .unwrap_or_else(|e| panic!("token {argv:?}: {}", e.message()));
        });
        let via_doc = appended(&dir_t, before_t);
        assert_eq!(local, via_doc, "{role} {argv:?}: same events");
    }
}

// ---------------------------------------------------------------------
// `attention clear`, `close`/`reopen`, `correct` and `report show`: the
// remaining verbs a role runs, each executed on the hub.
// ---------------------------------------------------------------------

/// Append an open `stalled` attention for `role` and return its seq.
fn raise_stalled(dir: &Path, role: &str) -> u64 {
    crate::store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("stage"),
                EventKind::AttentionRaised {
                    role: role.into(),
                    reason: "stalled".into(),
                    detail: "no screen change".into(),
                    needs_user: false,
                    account: None,
                    reset_at_ms: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let state = crate::store::load_state(dir).unwrap();
    state
        .attention
        .iter()
        .find(|a| a.reason == "stalled" && a.role == role)
        .unwrap()
        .seq
}

#[tokio::test]
async fn a_director_token_clears_an_attention() {
    let root = tmp("attention-clear");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let seq = raise_stalled(&dir, "actor-t1-c1");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();

    let out = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::AttentionClear { target: seq },
    )
    .await
    .expect("attention clear answered ok");
    assert!(out.contains("attention.cleared"), "{out}");

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let cleared = events
        .iter()
        .find(|e| matches!(&e.kind, EventKind::AttentionCleared { target, .. } if *target == seq))
        .expect("an attention.cleared");
    assert_eq!(cleared.by.role, "director");
    assert_eq!(cleared.by.via.as_deref(), Some("doc"));
}

#[tokio::test]
async fn a_director_token_corrects_a_recorded_event() {
    let root = tmp("correct");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let created = events
        .iter()
        .find(|e| matches!(e.kind, EventKind::TaskCreated { .. }))
        .unwrap()
        .seq;
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();

    let mut set = BTreeMap::new();
    set.insert("title".to_string(), "renamed".to_string());
    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Correct {
            event: created,
            reason: "typo".into(),
            set,
        },
    )
    .await
    .expect("correct answered ok");

    let state = crate::store::load_state(&dir).unwrap();
    assert_eq!(state.tasks["t1"].title, "renamed", "the correction applies");
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let correction = events
        .iter()
        .find(|e| matches!(e.kind, EventKind::Correction { .. }))
        .expect("a correction");
    assert_eq!(correction.by.role, "director");
    assert_eq!(correction.by.via.as_deref(), Some("doc"));
}

#[tokio::test]
async fn a_director_token_closes_a_held_role() {
    let root = tmp("close");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    // A clean start, close and reopen leave the role `held` (a reopened person
    // is desired again); `close` is that hold's release — a valid person verb.
    for kind in [
        EventKind::RoleStarted {
            role: "actor-t1-c1".into(),
            terminal: Some("bl-acme-t1".into()),
            actor: None,
            session_id: Some("sess-1".into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
        EventKind::RoleClosed {
            role: "actor-t1-c1".into(),
            reason: None,
        },
        EventKind::RoleReopen {
            role: "actor-t1-c1".into(),
        },
    ] {
        crate::store::append(&dir, move |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: backlot_model::NewEvent::new(backlot_model::EventBy::role("stage"), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    assert!(
        crate::store::load_state(&dir).unwrap().roles["actor-t1-c1"].held,
        "the role is held before the close"
    );
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();

    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Close {
            person: "actor-t1-c1".into(),
        },
    )
    .await
    .expect("close answered ok");
    let state = crate::store::load_state(&dir).unwrap();
    assert!(!state.roles["actor-t1-c1"].held, "the hold is released");
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let close = events
        .iter()
        .find(|e| matches!(&e.kind, EventKind::RoleRelease { role } if role == "actor-t1-c1"))
        .expect("a role.release");
    assert_eq!(close.by.role, "director");
    assert_eq!(close.by.via.as_deref(), Some("doc"));
}

#[tokio::test]
async fn a_director_token_reopens_a_closed_role() {
    let root = tmp("reopen");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    // A closed role with a recorded session is the one `reopen` brings back.
    for kind in [
        EventKind::RoleStarted {
            role: "actor-t1-c1".into(),
            terminal: Some("bl-acme-t1".into()),
            actor: None,
            session_id: Some("sess-1".into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
        EventKind::RoleClosed {
            role: "actor-t1-c1".into(),
            reason: None,
        },
    ] {
        crate::store::append(&dir, move |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: backlot_model::NewEvent::new(backlot_model::EventBy::role("stage"), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();

    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Reopen {
            person: "actor-t1-c1".into(),
        },
    )
    .await
    .expect("reopen answered ok");
    let state = crate::store::load_state(&dir).unwrap();
    assert!(state.roles["actor-t1-c1"].held, "the role is held again");
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let reopen = events
        .iter()
        .find(|e| matches!(&e.kind, EventKind::RoleReopen { role } if role == "actor-t1-c1"))
        .expect("a role.reopen");
    assert_eq!(reopen.by.role, "director");
    assert_eq!(reopen.by.via.as_deref(), Some("doc"));
}

#[tokio::test]
async fn a_report_show_read_returns_the_file_verbatim() {
    let root = tmp("report-show");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    std::fs::create_dir_all(dir.join("reports")).unwrap();
    std::fs::write(dir.join("reports/1-report.md"), "the report body\n").unwrap();
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "producer").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "producer", "bl-acme-producer", 1)
        .unwrap();

    let out = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::ReportShow {
            file: "reports/1-report.md".into(),
        },
    )
    .await
    .expect("report show answered ok");
    assert_eq!(out, "the report body\n", "the hub's answer is the file");
}

// ---------------------------------------------------------------------
// Refusals: a verb the role may not run is refused with the same wording
// and posts nothing.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_role_refused_verb_uses_the_hub_wording_and_posts_nothing() {
    let root = tmp("refusals");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "producer").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "producer", "bl-acme-producer", 1)
        .unwrap();

    // `priority` is the user's or the director's — the hub's role gate
    // refuses a producer's request with the hub's own line.
    let err = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Priority {
            task: Some("t1".into()),
            level: Priority::High,
        },
    )
    .await
    .expect_err("a producer's priority is refused");
    assert!(
        err.message().contains("role 'producer' cannot do this"),
        "{}",
        err.message()
    );
    assert!(
        err.message().contains("the user or the director"),
        "{}",
        err.message()
    );
}

#[test]
fn a_role_refused_own_activity_or_unready_ask_run_posts_nothing() {
    let root = tmp("person-only");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "producer", "bl-acme-producer", 1)
        .unwrap();
    let mut env = role_env(&token, &core.socket);
    env.vars.insert("BACKLOT_ROLE".into(), "producer".into());
    env.vars.remove("BACKLOT_TASK");

    // `design sign` and `studio finish` are the person's; `ask --run` without
    // a guard snapshot fails closed on the role side before posting anything.
    for args in [
        vec!["design", "sign"],
        vec!["studio", "finish", "--reason", "done"],
        vec![
            "ask",
            "--run",
            "--why",
            "why",
            "--",
            "git",
            "push",
            "origin",
            "HEAD:feat",
        ],
    ] {
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let code = crate::role_dispatch::maybe_role(&argv, &env).expect("handled");
        assert_ne!(
            format!("{code:?}"),
            "ExitCode(unix_exit_status(0))",
            "{args:?} is refused"
        );
        assert!(
            core.doc_named(&role_req_doc(&rid)).is_none(),
            "{args:?} posts nothing"
        );
    }
}

#[test]
fn parity_ask_run_matches_local_outward_requested() {
    let setup = |label: &str, machine: Option<&str>, mbase: Option<PathBuf>| {
        let root = tmp(label);
        let dir = crate::store::studio_dir(&root, "acme");
        let bare = root.join("bare.git");
        let repo = mbase
            .as_ref()
            .map(|b| b.join("repo"))
            .unwrap_or_else(|| root.join("repo"));
        std::fs::create_dir_all(&bare).unwrap();
        crate::cli_testkit::git(&bare, &["init", "--bare", "-b", "main"]);
        std::fs::create_dir_all(&repo).unwrap();
        crate::cli_testkit::git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("f"), "base\n").unwrap();
        crate::cli_testkit::git(&repo, &["add", "."]);
        crate::cli_testkit::git(&repo, &["commit", "-m", "base"]);
        crate::cli_testkit::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
        crate::cli_testkit::git(&repo, &["push", "-u", "origin", "main"]);

        std::fs::create_dir_all(&dir).unwrap();
        let act = backlot_model::event::ActorIdentity {
            runner: "fake".into(),
            runner_version: None,
            model: "m".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
        };
        let created = EventKind::StudioCreated {
            studio_kind: None,
            title: "acme".into(),
            repo: repo.to_string_lossy().into_owned(),
            members: Vec::new(),
            no_git: false,
            mode: backlot_model::event::StudioMode::Standard,
            roles: Box::new(backlot_model::event::RoleConfigs {
                producer: act.clone(),
                director: act.clone(),
                writer: act.clone(),
                supervisor: None,
            }),
            candidates: vec![backlot_model::event::Candidate {
                name: "actor-a".into(),
                runner: act.runner.clone(),
                runner_version: None,
                model: act.model.clone(),
                effort: act.effort.clone(),
                permission_profile: act.permission_profile.clone(),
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
            push: backlot_model::event::PushPolicy {
                protected_branches: vec!["main".into()],
                protect_tags: true,
                protect_default_branch: true,
                remotes: vec![backlot_model::push_policy::RecordedRemote {
                    repo: None,
                    name: "origin".into(),
                    url: bare.to_string_lossy().into_owned(),
                }],
            },
            design_gate: backlot_model::event::DesignGate::Off,
            machine: machine.map(String::from),
            compaction: Default::default(),
            park_after_s: backlot_model::park::default_park_after_s(),
        };
        let mut init_events = vec![("user", created)];
        if let Some(ref b) = mbase {
            init_events.push((
                "stage",
                EventKind::StudioWorker {
                    path: b.to_string_lossy().into_owned(),
                },
            ));
        }
        init_events.extend([
            (
                "producer",
                EventKind::ReqVersion {
                    version: 1,
                    file: "req/v1.md".into(),
                    summary: "v1".into(),
                },
            ),
            (
                "director",
                backlot_model::testkit::task_created("t1", "feature", 1),
            ),
            (
                "director",
                EventKind::TaskCast {
                    task: "t1".into(),
                    candidate: "actor-a".into(),
                    actor: act,
                    reason: "fit".into(),
                    tier_override: false,
                    priority: None,
                },
            ),
        ]);
        for (by, kind) in init_events {
            crate::store::append(&dir, |_, _| {
                Ok::<_, std::convert::Infallible>(crate::store::Pending {
                    event: backlot_model::NewEvent::new(backlot_model::EventBy::role(by), kind),
                    files: Vec::new(),
                })
            })
            .unwrap();
        }
        let work = mbase
            .as_ref()
            .map(|b| b.join("work/t1"))
            .unwrap_or_else(|| dir.join("work/t1"));
        std::fs::create_dir_all(work.parent().unwrap()).unwrap();
        crate::cli_testkit::git(
            &repo,
            &["worktree", "add", "-b", "feat/x", work.to_str().unwrap()],
        );
        (root, dir, repo, work, bare)
    };

    let (local_root, local_dir, _, _local_work, _) = setup("askrun-local", None, None);
    let local_env = Env {
        vars: BTreeMap::from([
            (
                "BACKLOT_STATE_DIR".into(),
                local_root.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".into(), "acme".into()),
            ("BACKLOT_ROLE".into(), "actor-t1-c1".into()),
            ("BACKLOT_TASK".into(), "t1".into()),
        ]),
    };
    let argv: Vec<String> = [
        "ask",
        "--run",
        "--why",
        "ship main",
        "--",
        "git",
        "push",
        "origin",
        "HEAD:main",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    crate::cli_testkit::run_no_role_ancestor(&argv, &local_env).expect("local ask --run");

    let mbase_tmp = tmp("askrun-tok-base");
    let mbase = mbase_tmp.path().to_path_buf();
    let (tok_root, tok_dir, tok_repo, tok_work, tok_bare) =
        setup("askrun-tok", Some("host-b"), Some(mbase.clone()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = FakeHcCore::spawn(tok_root.join("hc.sock"), "core-a");
    for (prefix, stdout, code) in [
        (vec!["git", "config", "--local"], "", 1),
        (vec!["git", "config", "--bool"], "", 1),
        (vec!["git", "config", "--get-all"], "", 1),
        (vec!["git", "config", "--get-regexp"], "", 1),
        (vec!["git", "config", "--get"], "", 1),
        (vec!["git", "show-ref"], "", 1),
        (
            vec!["git", "rev-parse", "--is-inside-work-tree"],
            "true\n",
            0,
        ),
        (
            vec!["git", "rev-parse", "--show-toplevel"],
            &format!("{}\n", tok_work.display()),
            0,
        ),
        (
            vec!["git", "rev-parse", "--git-common-dir"],
            &format!("{}/.git\n", tok_repo.display()),
            0,
        ),
        (
            vec!["git", "symbolic-ref", "--quiet", "--short", "HEAD"],
            "feat/x\n",
            0,
        ),
        (
            vec!["git", "remote", "get-url"],
            &format!("{}\n", tok_bare.display()),
            0,
        ),
    ] {
        core.script_exec(crate::server_fake_core::ExecScript {
            on: Some("host-b".into()),
            argv_prefix: Some(prefix.into_iter().map(String::from).collect()),
            line: None,
            stdout: stdout.to_string(),
            stderr: String::new(),
            code,
            timed_out: false,
            truncated: false,
            once: false,
        });
    }
    let stage = rt.block_on(stage_for(&core, &tok_root, &tok_dir, "actor-t1-c1"));
    let mut docs = RoleDocs::load(&tok_dir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let state = crate::store::load_state(&tok_dir).unwrap();
    let snap = backlot_model::guard_snapshot::GuardSnapshot::from_state("acme", &state).unwrap();
    std::fs::write(mbase.join("guard.json"), serde_json::to_vec(&snap).unwrap()).unwrap();
    let mut menv = role_env(&token, &core.socket);
    menv.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mbase.to_string_lossy().into_owned(),
    );
    menv.vars
        .insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    menv.vars.insert("BACKLOT_TASK".into(), "t1".into());

    let role_code = std::thread::scope(|s| {
        let handle = s.spawn(|| crate::role_dispatch::maybe_role(&argv, &menv).expect("handled"));
        for _ in 0..80 {
            std::thread::sleep(std::time::Duration::from_millis(15));
            let _ = rt.block_on(crate::role_consume::drain_studio(
                &stage,
                &mut docs,
                &tok_dir,
                "acme",
                crate::live::now_ms(),
            ));
            if crate::store::load_events(&tok_dir)
                .unwrap()
                .0
                .iter()
                .any(|e| matches!(e.kind, EventKind::OutwardRequested { .. }))
            {
                break;
            }
        }
        handle.join().unwrap()
    });
    assert_eq!(format!("{role_code:?}"), "ExitCode(unix_exit_status(0))");

    let local_out = crate::store::load_events(&local_dir)
        .unwrap()
        .0
        .into_iter()
        .find_map(|e| match e.kind {
            EventKind::OutwardRequested {
                role,
                task,
                command,
                argv,
                why,
                ..
            } => Some((role, task, command, argv, why)),
            _ => None,
        })
        .expect("local outward.requested");
    let tok_out = crate::store::load_events(&tok_dir)
        .unwrap()
        .0
        .into_iter()
        .find_map(|e| match e.kind {
            EventKind::OutwardRequested {
                role,
                task,
                command,
                argv,
                why,
                ..
            } => Some((role, task, command, argv, why)),
            _ => None,
        })
        .expect("token outward.requested");
    assert_eq!(tok_out, local_out);
}

// ---------------------------------------------------------------------
// A hub studio is unchanged: the new verbs stay local, with no doc traffic.
// ---------------------------------------------------------------------

#[test]
fn a_hub_studios_carried_verbs_append_locally_and_issue_no_documents() {
    let root = tmp("hub-unchanged");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let env = Env {
        vars: BTreeMap::from([
            (
                "BACKLOT_STATE_DIR".into(),
                root.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".into(), "acme".into()),
            ("BACKLOT_ROLE".into(), "director".into()),
        ]),
    };
    // No token: an ordinary local append, no `role-docs.json`.
    let argv: Vec<String> = ["halt", "--reason", "wrong base"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    crate::cli_testkit::run_no_role_ancestor(&argv, &env).expect("local halt");
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let halt = events
        .iter()
        .find(|e| matches!(e.kind, EventKind::StudioHalted { .. }))
        .expect("a local studio.halted");
    assert_eq!(halt.by.via, None, "a hub role carries no via");
    assert!(!dir.join("role-docs.json").exists(), "no role documents");
}

// ---------------------------------------------------------------------
// Prompt advice: `ask --prompt` is carried on the machine-role wire and
// the hub stores the open attention seq on the linked ask event.
// ---------------------------------------------------------------------

#[tokio::test]
async fn prompt_advice_maps_and_dispatches_through_the_role_wire() {
    let root = tmp("prompt-advice");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let mut attention_seq = 0;
    for (by, kind) in [
        (
            "stage",
            EventKind::RoleStarted {
                role: "actor-t1-c1".into(),
                terminal: Some("t9".into()),
                actor: None,
                session_id: None,
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        ),
        (
            "stage",
            EventKind::AttentionRaised {
                role: "actor-t1-c1".into(),
                reason: PERMISSION_PROMPT.into(),
                detail: "git push origin main".into(),
                needs_user: true,
                account: None,
                reset_at_ms: None,
            },
        ),
    ] {
        let stamped = crate::store::append(&dir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: backlot_model::NewEvent::new(backlot_model::EventBy::role(by), kind.clone()),
                files: Vec::new(),
            })
        })
        .unwrap();
        if matches!(kind, EventKind::AttentionRaised { .. }) {
            attention_seq = stamped.seq;
        }
    }

    let argv = [
        "ask",
        "--prompt",
        "actor-t1-c1",
        "--advise",
        "allow",
        "--why",
        "worktree-only",
    ]
    .map(String::from);
    let (_common, cmd) = crate::args::parse(&argv).unwrap();
    assert!(crate::role_map::carries(&cmd), "ask --prompt must carry");
    let action = crate::role_map::to_action(&cmd, None).expect("map ask --prompt");
    assert!(matches!(
        action,
        RoleAction::AskPrompt {
            ref role,
            advise: ApprovalDecision::Allow,
            ref why,
        } if role == "actor-t1-c1" && why == "worktree-only"
    ));

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();
    post_drain_answer(&core, &stage, &dir, &mut docs, &token, action)
        .await
        .expect("prompt advice dispatch answers ok");

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let advice = events.last().expect("linked advice event");
    assert_eq!(advice.by.role, "director");
    assert_eq!(advice.by.via.as_deref(), Some("doc"));
    let EventKind::MessageQueued {
        prompt: Some(prompt),
        purpose,
        ..
    } = &advice.kind
    else {
        panic!("expected prompt-linked ask, got {:?}", advice.kind);
    };
    assert_eq!(purpose.as_deref(), Some("ask"));
    assert_eq!(prompt.role, "actor-t1-c1");
    assert_eq!(prompt.attention, attention_seq);
    assert_eq!(prompt.advise, ApprovalDecision::Allow);
    assert_eq!(prompt.why, "worktree-only");
}
