//! B4 slice 5: a machine role's `backlot` talks to the hub through its own
//! documents. The role appends a request to `bl.r.<rid>` on its local core;
//! the hub reads `bl.r.<rid>` with `doc.get{on}`, runs the verb as that role,
//! writes the answer to `bl.a.<rid>`, and the role prints it. All on the fake
//! core — never a real machine. A hub studio is unchanged.
//!
//! One `FakeHcCore` stands in for both the machine's core and the hub's: its
//! `doc.get`/`doc.set` reach the same store whatever `on` carries (exactly
//! what the hub's routed `doc.get{on}` does against the machine's core).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::event::{ActorIdentity, EventKind};
use backlot_model::req_wire::validate_timestamp;
use backlot_model::role_wire::{
    MAX_ROLE_ACKS, MAX_ROLE_BODY_BYTES, ROLE_REQ_SCHEMA, RoleAckDoc, RoleAction, RoleBody,
    RoleEnvelope, RoleReqDoc, role_ack_doc, role_key, role_key_hex, role_req_doc, role_rid,
};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::args::Cmd;
use crate::cli::{Env, Fail};
use crate::daemon::Stage;
use crate::role_client::{RoleLink, new_req_id};
use crate::role_consume::AUTH_REFUSED;
use crate::role_docs::RoleDocs;
use crate::role_map::{run_action, to_action};
use crate::server_fake_core::FakeHcCore;
use crate::test_support::TestDir;

const MACHINE: &str = "host-b";
const BASE: &str = "/home/user/.local/state/backlot/remote/acme/";

pub(crate) fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-role-docs-{name}"))
}

pub(crate) fn actor() -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

/// A no-git studio with one task cast to `actor-a`, a requirement version,
/// a recorded machine base (machine studios only), and (with `machine`) a
/// machine.
pub(crate) fn seed_with(dir: &Path, machine: Option<&str>) {
    std::fs::create_dir_all(dir).unwrap();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme".into(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: true,
        mode: backlot_model::event::StudioMode::Standard,
        roles: Box::new(backlot_model::event::RoleConfigs {
            producer: actor(),
            director: actor(),
            writer: actor(),
            supervisor: None,
        }),
        candidates: vec![backlot_model::event::Candidate {
            name: "actor-a".into(),
            runner: actor().runner,
            runner_version: None,
            model: actor().model,
            effort: actor().effort,
            permission_profile: actor().permission_profile,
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
        design_gate: backlot_model::event::DesignGate::Off,
        machine: machine.map(String::from),
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    };
    let mut kinds: Vec<(&str, EventKind)> = vec![("user", created)];
    if machine.is_some() {
        kinds.push((
            "stage",
            EventKind::StudioWorker {
                path: BASE.to_string(),
            },
        ));
    }
    kinds.extend([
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
        (
            "director",
            EventKind::TaskCast {
                task: "t1".into(),
                candidate: "actor-a".into(),
                actor: actor(),
                reason: "picked".into(),
                tier_override: false,
                priority: None,
            },
        ),
    ]);
    for (role, kind) in kinds {
        crate::store::append(dir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: backlot_model::NewEvent::new(backlot_model::EventBy::role(role), kind),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
}

pub(crate) fn seed(dir: &Path) {
    seed_with(dir, Some(MACHINE));
}

pub(crate) fn role_env(token: &str, core_socket: &Path) -> Env {
    let mut vars = BTreeMap::new();
    vars.insert("BACKLOT_STUDIO".into(), "acme".into());
    vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    vars.insert("BACKLOT_TASK".into(), "t1".into());
    vars.insert("BACKLOT_ROLE_TOKEN".into(), token.into());
    vars.insert(
        "BACKLOT_STATE_DIR".into(),
        "/home/user/machine-state".into(),
    );
    vars.insert(
        "HC_SOCKET".into(),
        core_socket.to_string_lossy().into_owned(),
    );
    Env { vars }
}

pub(crate) fn endpoint(core: &FakeHcCore) -> Endpoint {
    Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: PathBuf::from("/tmp/fake"),
        config: PathBuf::from("/tmp/fake/config.toml"),
    })
}

pub(crate) async fn stage_on(core: &FakeHcCore, base: &Path, dir: &Path) -> Stage {
    let client = Client::connect(&endpoint(core), None)
        .await
        .expect("connect the fake core");
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage.env_vars = BTreeMap::from([
        ("BACKLOT_STUDIO".into(), "acme".into()),
        ("BACKLOT_ROLE".into(), "actor-t1-c1".into()),
        ("BACKLOT_TASK".into(), "t1".into()),
    ]);
    let state = crate::store::load_state(dir).unwrap();
    stage.cached.insert("acme".to_string(), state);
    stage
}

pub(crate) async fn link(core: &FakeHcCore, token: &str) -> RoleLink {
    let client = Client::connect(&endpoint(core), None)
        .await
        .expect("connect the fake core");
    RoleLink::new(token, client).expect("valid role token")
}

/// Post `action` signed with `token` as the role (no wait), then drain the
/// hub, then read the answer back.
pub(crate) async fn post_drain_answer(
    core: &FakeHcCore,
    stage: &Stage,
    dir: &Path,
    docs: &mut RoleDocs,
    token: &str,
    action: RoleAction,
) -> Result<String, Fail> {
    let link = link(core, token).await;
    let envelope = link
        .sign(new_req_id(), crate::live::now_ms(), &action)
        .unwrap();
    link.append(&envelope)
        .await
        .map_err(|e| Fail::refused(e.message().to_string()))?;
    crate::role_consume::drain_studio(stage, docs, dir, "acme", crate::live::now_ms())
        .await
        .unwrap();
    let (_, ack_val) = core
        .doc_named(&role_ack_doc(&link.rid))
        .expect("an answer doc");
    let acks: RoleAckDoc = serde_json::from_value(ack_val).unwrap();
    let ack = acks
        .acks
        .iter()
        .find(|a| a.req_id == envelope.req_id)
        .cloned()
        .expect("the answer");
    if ack.ok {
        Ok(ack.text().unwrap_or_default().to_string())
    } else {
        Err(Fail::refused(ack.error.unwrap_or_default()))
    }
}

// ---------------------------------------------------------------------
// deliver: one request into `bl.r.<rid>`, the hub appends `task.delivered`
// with `by: actor-…, via: "doc"`, and the report lands under `reports/`.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_role_token_deliver_posts_one_request_and_the_hub_appends_via_doc() {
    let root = tmp("deliver");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;

    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let report = root.join("report.md");
    std::fs::write(&report, "# delivery\n\nall green\n").unwrap();

    let cmd = Cmd::Deliver {
        commits: Some("aaa..bbb".into()),
        report,
        checks: Vec::new(),
        usage: None,
        evidence: Vec::new(),
    };
    let action = to_action(&cmd, None).unwrap();

    let answer = post_drain_answer(&core, &stage, &dir, &mut docs, &token, action)
        .await
        .expect("the deliver answered ok");
    assert!(answer.contains("delivered"), "{answer}");

    // `task.delivered` appended with `by: actor-t1-c1, via: "doc"`.
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let delivered = events
        .iter()
        .find(|e| matches!(e.kind, EventKind::TaskDelivered { .. }))
        .expect("a task.delivered");
    assert_eq!(delivered.by.role, "actor-t1-c1");
    assert_eq!(delivered.by.via.as_deref(), Some("doc"));

    // The report copied under the hub studio's `reports/`.
    let reports: Vec<_> = std::fs::read_dir(dir.join("reports"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        reports.iter().any(|f| f.contains("t1-d1")),
        "the report copied: {reports:?}"
    );
}

// ---------------------------------------------------------------------
// progress, tell, ask and status --json round-trip.
// ---------------------------------------------------------------------

#[tokio::test]
async fn progress_tell_ask_and_status_json_round_trip() {
    let root = tmp("roundtrip");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let p = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Progress {
            text: "step one done".into(),
            progress_kind: Default::default(),
        },
    )
    .await
    .unwrap();
    assert!(p.to_lowercase().contains("progress"), "{p}");

    let t = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Tell {
            role: "director".into(),
            text: RoleBody::unnamed("here is my note"),
            ask: false,
            note: false,
            answer: None,
        },
    )
    .await
    .unwrap();
    assert!(!t.is_empty(), "{t}");

    let a = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Ask {
            text: RoleBody::named("may I proceed?", "question.md"),
        },
    )
    .await
    .unwrap();
    assert!(!a.is_empty(), "{a}");

    let s = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Status {
            json: true,
            all: false,
            full: false,
        },
    )
    .await
    .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&s).expect("status --json is JSON");
    assert!(parsed.is_object(), "{s}");

    // Each write recorded under the role, via doc.
    let (events, _) = crate::store::load_events(&dir).unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.kind,
        EventKind::RoleProgress { text, .. } if text == "step one done"
    ) && e.by.role == "actor-t1-c1"
        && e.by.via.as_deref() == Some("doc")));
}

// ---------------------------------------------------------------------
// A duplicate request id is appended once and answered twice.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_duplicate_request_id_is_appended_once_and_answered_twice() {
    let root = tmp("dup");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let now = crate::live::now_ms();
    let envelope = RoleEnvelope::signed(
        "dup-1",
        now,
        &rid,
        &role_key(&token),
        &RoleAction::Progress {
            text: "once".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let raw = serde_json::to_value(&envelope).unwrap();

    let mut doc = RoleReqDoc {
        schema: ROLE_REQ_SCHEMA.into(),
        ..Default::default()
    };
    doc.queue.push(raw.clone());
    core.set_doc_named(&role_req_doc(&rid), serde_json::to_value(&doc).unwrap());
    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", now)
        .await
        .unwrap();

    // The same request arrives again (a CAS retry) and is drained again.
    core.set_doc_named(&role_req_doc(&rid), serde_json::to_value(&doc).unwrap());
    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", now)
        .await
        .unwrap();

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let progress: Vec<_> = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::RoleProgress { .. }))
        .collect();
    assert_eq!(progress.len(), 1, "appended once");

    let (_, ack_val) = core.doc_named(&role_ack_doc(&rid)).unwrap();
    let acks: RoleAckDoc = serde_json::from_value(ack_val).unwrap();
    let ack = acks.acks.iter().find(|a| a.req_id == "dup-1").unwrap();
    assert!(ack.ok, "answered ok from stored ack");
}

// ---------------------------------------------------------------------
// An expired request is refused.
// ---------------------------------------------------------------------

#[tokio::test]
async fn an_expired_request_is_refused() {
    let root = tmp("expired");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let now = crate::live::now_ms();
    let old = now - 10 * 60 * 1000;
    assert!(validate_timestamp(old, now).is_err());
    let envelope = RoleEnvelope::signed(
        "expired-1",
        old,
        &rid,
        &role_key(&token),
        &RoleAction::Progress {
            text: "too late".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let mut doc = RoleReqDoc::default();
    doc.queue.push(serde_json::to_value(&envelope).unwrap());
    core.set_doc_named(&role_req_doc(&rid), serde_json::to_value(&doc).unwrap());

    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", now)
        .await
        .unwrap();

    let (events, _) = crate::store::load_events(&dir).unwrap();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, EventKind::RoleProgress { .. })),
        "an expired request appends nothing"
    );
    let (_, ack_val) = core.doc_named(&role_ack_doc(&rid)).unwrap();
    let acks: RoleAckDoc = serde_json::from_value(ack_val).unwrap();
    let ack = acks.acks.iter().find(|a| a.req_id == "expired-1").unwrap();
    assert!(!ack.ok);
    assert!(ack.error.as_deref().unwrap_or_default().contains("expired"));
}

// ---------------------------------------------------------------------
// A body over 256 KiB is refused on the role side; no document is written.
// ---------------------------------------------------------------------

#[test]
fn a_body_over_256k_is_refused_on_the_role_side_and_no_document_is_written() {
    let root = tmp("bigbody");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let mut docs = RoleDocs::load(&dir);
    let (rid, _token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let report = root.join("big.md");
    std::fs::write(&report, "x".repeat(MAX_ROLE_BODY_BYTES + 1)).unwrap();
    let cmd = Cmd::Deliver {
        commits: Some("a..b".into()),
        report,
        checks: Vec::new(),
        usage: None,
        evidence: Vec::new(),
    };
    let err = to_action(&cmd, None).unwrap_err();
    assert!(
        err.message().contains(&MAX_ROLE_BODY_BYTES.to_string()),
        "{}",
        err.message()
    );
    assert!(
        core.doc_named(&role_req_doc(&rid)).is_none(),
        "no bl.r document for a refused body"
    );
}

// ---------------------------------------------------------------------
// The answer never comes: the role times out with the line-down message.
// ---------------------------------------------------------------------

#[tokio::test]
async fn the_answer_never_comes_and_the_role_times_out_with_the_line_down_message() {
    let root = tmp("timeout");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let link = link(&core, &token).await;

    let action = RoleAction::Progress {
        text: "waiting".into(),
        progress_kind: Default::default(),
    };
    let err = run_action(&link, action, std::time::Duration::from_millis(200))
        .await
        .unwrap_err();
    assert!(
        matches!(err, crate::cli::Fail::Unavailable(_)),
        "line-down timeout must report Fail::Unavailable: {err:?}"
    );
    assert!(
        err.message().contains("hub unreachable")
            && err.message().contains("when the line returns"),
        "{}",
        err.message()
    );
}

// ---------------------------------------------------------------------
// A `bl.r.*` under a rid the stage did not issue is ignored.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_request_under_an_unissued_rid_is_ignored() {
    let root = tmp("unissued");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let rogue_token = "fedcba9876543210fedcba9876543210";
    let rogue = role_rid(rogue_token);
    let envelope = RoleEnvelope::signed(
        "rogue-1",
        crate::live::now_ms(),
        &rogue,
        &role_key(rogue_token),
        &RoleAction::Progress {
            text: "from nowhere".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let mut doc = RoleReqDoc::default();
    doc.queue.push(serde_json::to_value(&envelope).unwrap());
    core.set_doc_named(&role_req_doc(&rogue), serde_json::to_value(&doc).unwrap());

    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", crate::live::now_ms())
        .await
        .unwrap();

    let (events, _) = crate::store::load_events(&dir).unwrap();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, EventKind::RoleProgress { .. })),
        "an unissued rid is ignored"
    );
    assert!(
        core.doc_named(&role_ack_doc(&rogue)).is_none(),
        "an unissued rid produces no ack document"
    );
}

// ---------------------------------------------------------------------
// A person-only verb from a token role is refused, and no request posts.
// ---------------------------------------------------------------------

#[test]
fn a_person_only_verb_from_a_token_role_is_refused_and_posts_nothing() {
    let root = tmp("person");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let env = role_env(&token, &core.socket);

    let args: Vec<String> = ["card", "apply", "c1"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let code = crate::role_dispatch::maybe_role(&args, &env).expect("handled");
    assert_ne!(
        format!("{code:?}"),
        "ExitCode(unix_exit_status(0))",
        "a person-only verb fails"
    );
    assert!(
        core.doc_named(&role_req_doc(&rid)).is_none(),
        "no request document for a refused verb"
    );
}

// ---------------------------------------------------------------------
// The token never appears in the ledger or any document; only the rid is
// kept on the hub.
// ---------------------------------------------------------------------

#[tokio::test]
async fn the_token_never_appears_in_the_ledger_or_any_document() {
    let root = tmp("tokensecret");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let report = root.join("report.md");
    std::fs::write(&report, "# done\n").unwrap();
    let action = to_action(
        &Cmd::Deliver {
            commits: Some("a..b".into()),
            report,
            checks: Vec::new(),
            usage: None,
            evidence: Vec::new(),
        },
        None,
    )
    .unwrap();
    post_drain_answer(&core, &stage, &dir, &mut docs, &token, action)
        .await
        .unwrap();

    let ledger = std::fs::read(dir.join("events.jsonl")).unwrap();
    assert!(
        !String::from_utf8_lossy(&ledger).contains(&token),
        "the token is not in the ledger"
    );
    for name in [role_req_doc(&rid), role_ack_doc(&rid)] {
        if let Some((_, val)) = core.doc_named(&name) {
            assert!(
                !val.to_string().contains(&token),
                "the token is not in {name}"
            );
        }
    }
    let role_docs = std::fs::read_to_string(dir.join("role-docs.json")).unwrap();
    assert!(
        !role_docs.contains(&token),
        "the token is not in role-docs.json"
    );
    assert!(role_docs.contains(&rid), "the rid is stored instead");
}

// ---------------------------------------------------------------------
// A restarted stage (the hub file rebuilt) still drains a running role.
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_restarted_stage_still_drains_a_running_roles_document() {
    let root = tmp("restart");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");

    let (_rid, token) = {
        let mut docs = RoleDocs::load(&dir);
        docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
            .unwrap()
    };

    // The role appends while no stage is running.
    let link = link(&core, &token).await;
    let envelope = link
        .sign(
            new_req_id(),
            crate::live::now_ms(),
            &RoleAction::Progress {
                text: "buffered".into(),
                progress_kind: Default::default(),
            },
        )
        .unwrap();
    link.append(&envelope).await.unwrap();

    // A fresh stage rebuilds the record from the hub file and drains it.
    let stage = stage_on(&core, &root, &dir).await;
    let mut rebuilt = RoleDocs::load(&dir);
    assert_eq!(rebuilt.records("acme").len(), 1, "the record rebuilt");
    crate::role_consume::drain_studio(&stage, &mut rebuilt, &dir, "acme", crate::live::now_ms())
        .await
        .unwrap();

    let (events, _) = crate::store::load_events(&dir).unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.kind,
        EventKind::RoleProgress { text, .. } if text == "buffered"
    )));
}

// ---------------------------------------------------------------------
// A hub studio is unchanged: no token, no role documents.
// ---------------------------------------------------------------------

#[test]
fn a_hub_studio_issues_no_role_documents() {
    let root = tmp("hub");
    let dir = crate::store::studio_dir(&root, "acme");
    seed_with(&dir, None);
    let state = crate::store::load_state(&dir).unwrap();
    assert!(state.studio.as_ref().unwrap().machine.is_none());
    let hub_env = Env {
        vars: BTreeMap::from([
            ("BACKLOT_STUDIO".into(), "acme".into()),
            ("BACKLOT_ROLE".into(), "producer".into()),
        ]),
    };
    assert!(hub_env.get("BACKLOT_ROLE_TOKEN").is_none());
    assert!(!dir.join("role-docs.json").exists());
}

// ---------------------------------------------------------------------
// Notices: a permission-prompt notice to a machine role names the mirror
// path and mirrors the attention file first; a hub role's is unchanged.
// ---------------------------------------------------------------------

fn add_permission_prompt(dir: &Path) -> u64 {
    crate::store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("stage"),
                EventKind::AttentionRaised {
                    role: "actor-t1-c1".into(),
                    reason: backlot_model::event::PERMISSION_PROMPT.into(),
                    detail: "waiting on a prompt".into(),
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
        .find(|a| a.reason == backlot_model::event::PERMISSION_PROMPT)
        .unwrap()
        .seq
}

#[tokio::test]
async fn a_permission_prompt_notice_to_a_machine_role_names_the_mirror_and_mirrors_first() {
    let root = tmp("notice");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let seq = add_permission_prompt(&dir);
    std::fs::create_dir_all(dir.join("attention")).unwrap();
    std::fs::write(dir.join(format!("attention/{seq}.txt")), "the screen\n").unwrap();

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let state = crate::store::load_state(&dir).unwrap();

    let notices = crate::notices::owed(&state, &dir);
    let permission = notices
        .iter()
        .find(|n| n.label == "attention")
        .expect("a permission-prompt notice");
    let hub_file = dir
        .join(format!("attention/{seq}.txt"))
        .display()
        .to_string();
    assert!(permission.body.contains(&hub_file), "{}", permission.body);

    let mirror_root = PathBuf::from(BASE).join("studio");
    let named = crate::deliver::mirror_named_files_for_test(
        MACHINE,
        &stage,
        &dir,
        &mirror_root,
        &permission.body,
    )
    .await
    .unwrap();
    assert!(
        !named.is_empty(),
        "the attention file was mirrored: {named:?}"
    );
    let rewritten = crate::deliver::rewrite_notice_paths_for_test(&permission.body, &named);
    let mirror_file = mirror_root.join(format!("attention/{seq}.txt"));
    assert!(
        rewritten.contains(&mirror_file.display().to_string()),
        "the body names the mirror path: {rewritten}"
    );
    let writes = core.writes_ending(&format!("attention/{seq}.txt"));
    assert!(
        writes.iter().any(|w| w.on.as_deref() == Some(MACHINE)),
        "the attention file mirrored to the machine: {writes:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&writes[0].body),
        "the screen\n",
        "the mirrored bytes are the attention file"
    );
}

#[test]
fn a_hub_roles_permission_notice_names_the_hub_path_unchanged() {
    let root = tmp("notice-hub");
    let dir = crate::store::studio_dir(&root, "acme");
    seed_with(&dir, None);
    let seq = add_permission_prompt(&dir);
    std::fs::create_dir_all(dir.join("attention")).unwrap();
    std::fs::write(dir.join(format!("attention/{seq}.txt")), "the screen\n").unwrap();
    let state = crate::store::load_state(&dir).unwrap();
    let notices = crate::notices::owed(&state, &dir);
    let permission = notices.iter().find(|n| n.label == "attention").unwrap();
    let hub_file = dir
        .join(format!("attention/{seq}.txt"))
        .display()
        .to_string();
    assert!(permission.body.contains(&hub_file), "{}", permission.body);
}

// ---------------------------------------------------------------------
// Fix round 1.
// ---------------------------------------------------------------------

/// Append a delivery so `t1` is `Delivered`, the state a review needs.
fn deliver_t1(dir: &Path) {
    crate::store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("actor-t1-c1"),
                EventKind::TaskDelivered {
                    task: "t1".into(),
                    delivery: 1,
                    actor: actor(),
                    commits: "a..b".into(),
                    report: "reports/t1-d1.md".into(),
                    requirement_version: 1,
                    checks: Vec::new(),
                    usage: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
}

/// A stage whose cached state is reloaded from `dir`, drained under `role`'s
/// token env (the task fallback for a fixed role reads it).
pub(crate) async fn stage_for(core: &FakeHcCore, base: &Path, dir: &Path, role: &str) -> Stage {
    let mut stage = stage_on(core, base, dir).await;
    stage.env_vars = BTreeMap::from([
        ("BACKLOT_STUDIO".into(), "acme".into()),
        ("BACKLOT_ROLE".into(), role.into()),
    ]);
    stage
        .cached
        .insert("acme".to_string(), crate::store::load_state(dir).unwrap());
    stage
}

// 1a. A director's `review --task t1` round-trips: the task is taken from
// `--task`, not `BACKLOT_TASK` (a director has none), and the review appends
// under the director with `via: "doc"`.
#[tokio::test]
async fn a_director_token_review_names_its_task_and_appends_via_doc() {
    let root = tmp("review");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    deliver_t1(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();

    // `--task t1` resolves the task; `BACKLOT_TASK` is unset for a director.
    let action = RoleAction::Review {
        task: Some("t1".into()),
        delivery: 1,
        verdict: backlot_model::event::Verdict::Accepted,
        conclusion: "looks good".into(),
        findings: None,
        upstream_changes: None,
        follow_ups: None,
    };
    let answer = post_drain_answer(&core, &stage, &dir, &mut docs, &token, action)
        .await
        .expect("the director review answered ok");
    assert!(!answer.is_empty(), "{answer}");

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let review = events
        .iter()
        .find(|e| matches!(e.kind, EventKind::TaskReviewed { .. }))
        .expect("a task.reviewed");
    match &review.kind {
        EventKind::TaskReviewed { task, .. } => assert_eq!(task, "t1"),
        _ => unreachable!(),
    }
    assert_eq!(review.by.role, "director");
    assert_eq!(review.by.via.as_deref(), Some("doc"));
}

// 1b. `cast --task t1` round-trips with the task from `--task`.
#[tokio::test]
async fn a_director_token_cast_names_its_task() {
    let root = tmp("cast");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    // A second task so a cast is meaningful; t1 is already cast.
    crate::store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("director"),
                backlot_model::testkit::task_created("t2", "feature", 1),
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "director").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "director", "bl-acme-director", 1)
        .unwrap();

    let action = RoleAction::Cast {
        task: Some("t2".into()),
        actor: "actor-a".into(),
        reason: "second".into(),
        priority: None,
        readonly: false,
    };
    let answer = post_drain_answer(&core, &stage, &dir, &mut docs, &token, action)
        .await
        .expect("the director cast answered ok");
    assert!(!answer.is_empty(), "{answer}");
    let (events, _) = crate::store::load_events(&dir).unwrap();
    let cast = events
        .iter()
        .rev()
        .find(|e| matches!(&e.kind, EventKind::TaskCast { task, .. } if task == "t2"))
        .expect("a task.cast on t2");
    assert_eq!(cast.by.role, "director");
    assert_eq!(cast.by.via.as_deref(), Some("doc"));
}

// 1c. An actor sending a different task still records against its own task:
// the hub forces the actor key's task, so `deliver --task t2` from
// `actor-t1-c1` appends on `t1`.
#[tokio::test]
async fn an_actor_cannot_move_its_task() {
    let root = tmp("actor-task");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    // A second task, cast to the same candidate, so t2 exists to name.
    crate::store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("director"),
                backlot_model::testkit::task_created("t2", "feature", 1),
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    crate::store::append(&dir, |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(
                backlot_model::EventBy::role("director"),
                EventKind::TaskCast {
                    task: "t2".into(),
                    candidate: "actor-a".into(),
                    actor: actor(),
                    reason: "picked".into(),
                    tier_override: false,
                    priority: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "actor-t1-c1").await;
    let mut docs = RoleDocs::load(&dir);
    let (_rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let report = root.join("report.md");
    std::fs::write(&report, "# done\n").unwrap();
    // The request names `t2`, but the actor key's task is `t1`.
    let action = RoleAction::Deliver {
        task: Some("t2".into()),
        commits: Some("a..b".into()),
        report: RoleBody::named("# done\n", "report.md"),
        checks: Vec::new(),
        usage: None,
    };
    let _ = post_drain_answer(&core, &stage, &dir, &mut docs, &token, action).await;

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let delivered = events
        .iter()
        .find(|e| matches!(e.kind, EventKind::TaskDelivered { .. }))
        .expect("a task.delivered");
    match &delivered.kind {
        EventKind::TaskDelivered { task, .. } => {
            assert_eq!(task, "t1", "an actor records against its own task")
        }
        _ => unreachable!(),
    }
}

// 2. A verb the pair does not carry is refused, posts nothing and creates no
// local ledger under the env's `BACKLOT_STATE_DIR`.
#[tokio::test]
async fn an_uncarried_verb_is_refused_and_touches_no_ledger() {
    let root = tmp("uncarried");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let machine_state = root.join("machine-state");
    let env = role_env(&token, &core.socket);
    let env = {
        let mut e = env;
        e.vars.insert(
            "BACKLOT_STATE_DIR".into(),
            machine_state.to_string_lossy().into_owned(),
        );
        e
    };

    // Verbs no slice carries: `metrics` and `cast --suggest`
    // (a read answered on the hub, not a ledger append the pair carries).
    for args in [vec!["metrics"], vec!["cast", "--task", "t1", "--suggest"]] {
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let code = crate::role_dispatch::maybe_role(&argv, &env).expect("handled");
        assert_ne!(
            format!("{code:?}"),
            "ExitCode(unix_exit_status(0))",
            "{args:?} is refused"
        );
    }
    // No request document was written and no local ledger was created.
    assert!(
        core.doc_named(&role_req_doc(&rid)).is_none(),
        "no request document for an uncarried verb"
    );
    assert!(
        !machine_state.exists(),
        "no local ledger under BACKLOT_STATE_DIR"
    );
}

// 3. A drain whose `doc.get{on}` errors twice in a row logs once.
#[tokio::test]
async fn a_drain_that_fails_twice_logs_one_line() {
    let root = tmp("drain-log");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_for(&core, &root, &dir, "actor-t1-c1").await;
    let mut docs = RoleDocs::load(&dir);
    docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    // The machine's `doc.get{on}` answers `unavailable`, twice.
    core.script_doc_get_error("the machine is down");
    let first = crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", 1)
        .await
        .unwrap_err();
    let second = crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", 1)
        .await
        .unwrap_err();
    assert_eq!(first.message(), second.message(), "the same line");

    // The once-set logs the first and suppresses the second.
    assert!(stage.log_role_doc_error("acme", &first), "first prints");
    assert!(
        !stage.log_role_doc_error("acme", &second),
        "the same line is not printed twice"
    );
    assert_eq!(stage.role_doc_logged.borrow().len(), 1);
}

// =====================================================================
// B4 slice 6: the hub trusts only requests its own roles signed.
// =====================================================================

fn progress_count(dir: &Path) -> usize {
    let (events, _) = crate::store::load_events(dir).unwrap();
    events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::RoleProgress { .. }))
        .count()
}

fn push_and_drain<'a>(
    core: &'a FakeHcCore,
    stage: &'a Stage,
    dir: &'a Path,
    docs: &'a mut RoleDocs,
    rid: &'a str,
    raw: serde_json::Value,
    now_ms: u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Vec<backlot_model::role_wire::RoleAck>> + 'a>>
{
    Box::pin(async move {
        let mut doc = RoleReqDoc {
            schema: ROLE_REQ_SCHEMA.into(),
            ..Default::default()
        };
        doc.queue.push(raw);
        core.set_doc_named(&role_req_doc(rid), serde_json::to_value(&doc).unwrap());
        crate::role_consume::drain_studio(stage, docs, dir, "acme", now_ms)
            .await
            .unwrap();
        let (_, ack_val) = core
            .doc_named(&role_ack_doc(rid))
            .expect("an answer doc after refusal or execution");
        serde_json::from_value::<RoleAckDoc>(ack_val).unwrap().acks
    })
}

#[test]
fn a_signed_cli_request_from_the_right_token_appends_via_doc() {
    let root = tmp("signed-cli");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let (rid, token) = {
        let mut docs = RoleDocs::load(&dir);
        docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
            .unwrap()
    };
    let env = role_env(&token, &core.socket);

    let sock = core.socket.clone();
    let dir_c = dir.clone();
    let root_c = root.to_path_buf();
    let drainer = std::thread::spawn(move || {
        crate::link::runtime().unwrap().block_on(async move {
            let core_ep = Endpoint::Local(Local {
                session: "fake".into(),
                socket: sock.clone(),
                holder_socket: sock.with_extension("holder.sock"),
                state: PathBuf::from("/tmp/fake"),
                config: PathBuf::from("/tmp/fake/config.toml"),
            });
            let client = Client::connect(&core_ep, None).await.unwrap();
            let mut stage = Stage::for_test(client);
            stage.base = root_c;
            stage.cached.insert(
                "acme".to_string(),
                crate::store::load_state(&dir_c).unwrap(),
            );
            let mut docs = RoleDocs::load(&dir_c);
            let deadline = std::time::Instant::now() + crate::role_client::DEFAULT_WAIT;
            while std::time::Instant::now() < deadline {
                if crate::role_consume::drain_studio(
                    &stage,
                    &mut docs,
                    &dir_c,
                    "acme",
                    crate::live::now_ms(),
                )
                .await
                .unwrap()
                    > 0
                {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            panic!("timed out waiting for signed CLI request");
        });
    });

    let argv: Vec<String> = ["progress", "signed from cli"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let code = crate::role_dispatch::maybe_role(&argv, &env).expect("handled");
    assert_eq!(format!("{code:?}"), "ExitCode(unix_exit_status(0))");
    drainer.join().unwrap();

    let (events, _) = crate::store::load_events(&dir).unwrap();
    let prog = events
        .iter()
        .find(|e| matches!(&e.kind, EventKind::RoleProgress { text, .. } if text == "signed from cli"))
        .expect("signed CLI progress appended");
    assert_eq!(prog.by.role, "actor-t1-c1");
    assert_eq!(prog.by.via.as_deref(), Some("doc"));
    assert!(core.doc_named(&role_ack_doc(&rid)).is_some());
}

#[tokio::test]
async fn an_unsigned_request_is_refused_and_appends_nothing() {
    let root = tmp("unsigned");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, _token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let now = crate::live::now_ms();
    let unsigned = RoleEnvelope::new(
        "unsigned-1",
        now,
        &RoleAction::Progress {
            text: "forged".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        serde_json::to_value(&unsigned).unwrap(),
        now,
    )
    .await;

    assert_eq!(progress_count(&dir), 0, "unsigned request appends nothing");
    let ack = acks.iter().find(|a| a.req_id == "unsigned-1").unwrap();
    assert!(!ack.ok);
    assert_eq!(ack.error.as_deref(), Some(AUTH_REFUSED));
    assert!(!ack.error.as_deref().unwrap_or_default().contains(&rid));
}

#[tokio::test]
async fn a_request_signed_with_another_roles_token_is_refused_and_appends_nothing() {
    let root = tmp("other-role-token");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (actor_rid, _actor_token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let (_dir_rid, director_token) = docs
        .issue("acme", "director", "bl-acme-director", 2)
        .unwrap();

    let now = crate::live::now_ms();
    // Director signs for actor's rid with director's token.
    let forged = RoleEnvelope::signed(
        "cross-role-1",
        now,
        &actor_rid,
        &role_key(&director_token),
        &RoleAction::Progress {
            text: "impersonated".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &actor_rid,
        serde_json::to_value(&forged).unwrap(),
        now,
    )
    .await;

    assert_eq!(progress_count(&dir), 0, "cross-role token appends nothing");
    let ack = acks.iter().find(|a| a.req_id == "cross-role-1").unwrap();
    assert!(!ack.ok);
    assert_eq!(ack.error.as_deref(), Some(AUTH_REFUSED));
}

#[tokio::test]
async fn a_request_signed_with_a_wrong_key_is_refused_and_appends_nothing() {
    let root = tmp("wrong-key");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, _token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let now = crate::live::now_ms();
    let wrong_key = [0x42u8; 32];
    let forged = RoleEnvelope::signed(
        "wrong-key-1",
        now,
        &rid,
        &wrong_key,
        &RoleAction::Progress {
            text: "wrong key".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        serde_json::to_value(&forged).unwrap(),
        now,
    )
    .await;

    assert_eq!(progress_count(&dir), 0);
    let ack = acks.iter().find(|a| a.req_id == "wrong-key-1").unwrap();
    assert!(!ack.ok);
    assert_eq!(ack.error.as_deref(), Some(AUTH_REFUSED));
}

#[tokio::test]
async fn a_tampered_action_after_signing_is_refused_before_parsing_and_appends_nothing() {
    let root = tmp("tampered-action");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let now = crate::live::now_ms();
    let mut env = RoleEnvelope::signed(
        "tamper-1",
        now,
        &rid,
        &role_key(&token),
        &RoleAction::Progress {
            text: "original".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    env.action = serde_json::json!({ "kind": "progress", "text": "tampered" });
    let acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        serde_json::to_value(&env).unwrap(),
        now,
    )
    .await;
    assert_eq!(progress_count(&dir), 0);
    let ack = acks.iter().find(|a| a.req_id == "tamper-1").unwrap();
    assert!(!ack.ok);
    assert_eq!(ack.error.as_deref(), Some(AUTH_REFUSED));

    // Also prove MAC verification runs BEFORE action parsing: an invalid/unparseable
    // action with a bad MAC receives AUTH_REFUSED, never a parse error.
    let mut unparseable = RoleEnvelope::signed(
        "tamper-unparseable",
        now,
        &rid,
        &role_key(&token),
        &RoleAction::Progress {
            text: "original".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    unparseable.action = serde_json::json!({ "kind": "not-a-valid-action" });
    let acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        serde_json::to_value(&unparseable).unwrap(),
        now,
    )
    .await;
    let ack = acks
        .iter()
        .find(|a| a.req_id == "tamper-unparseable")
        .unwrap();
    assert!(!ack.ok);
    assert_eq!(ack.error.as_deref(), Some(AUTH_REFUSED));

    // Tampering with `req_id` or `ts_ms` after signing is refused too.
    let mut tampered_id = RoleEnvelope::signed(
        "tamper-id-orig",
        now,
        &rid,
        &role_key(&token),
        &RoleAction::Progress {
            text: "original".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    tampered_id.req_id = "tamper-id-moved".into();
    let acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        serde_json::to_value(&tampered_id).unwrap(),
        now,
    )
    .await;
    assert_eq!(
        acks.iter()
            .find(|a| a.req_id == "tamper-id-moved")
            .unwrap()
            .error
            .as_deref(),
        Some(AUTH_REFUSED)
    );
    assert_eq!(progress_count(&dir), 0);
}

#[tokio::test]
async fn a_replayed_req_id_gets_stored_ack_and_bad_macs_cannot_evict_or_overwrite_it() {
    let root = tmp("replay-hardening");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let now = crate::live::now_ms();
    let signed = RoleEnvelope::signed(
        "rep-1",
        now,
        &rid,
        &role_key(&token),
        &RoleAction::Progress {
            text: "once".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let signed_val = serde_json::to_value(&signed).unwrap();
    let first_acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        signed_val.clone(),
        now,
    )
    .await;
    let first_ack = first_acks
        .iter()
        .find(|a| a.req_id == "rep-1")
        .unwrap()
        .clone();
    assert!(first_ack.ok);
    assert_eq!(progress_count(&dir), 1);

    // An attacker sends an unsigned request with the same `req_id` and 65 more
    // unsigned spam requests: none are remembered in `seen`, and none evict `rep-1`.
    let mut doc = RoleReqDoc::default();
    let mut forged = signed.clone();
    forged.mac = None;
    doc.queue.push(serde_json::to_value(&forged).unwrap());
    for i in 0..=MAX_ROLE_ACKS {
        let mut spam = RoleEnvelope::new(
            format!("spam-{i}"),
            now,
            &RoleAction::Progress {
                text: "spam".into(),
                progress_kind: Default::default(),
            },
        )
        .unwrap();
        spam.mac = None;
        doc.queue.push(serde_json::to_value(&spam).unwrap());
    }
    core.set_doc_named(&role_req_doc(&rid), serde_json::to_value(&doc).unwrap());
    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", now)
        .await
        .unwrap();
    assert_eq!(progress_count(&dir), 1);
    assert_eq!(docs.cached_ack(&rid, "rep-1"), Some(first_ack.clone()));

    // Now the legitimate role replays the genuine signed request (after clearing
    // `bl.a.<rid>` so we observe the hub answering from `seen` again).
    core.set_doc_named(
        &role_ack_doc(&rid),
        serde_json::to_value(RoleAckDoc::default()).unwrap(),
    );
    let replay_acks = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        signed_val.clone(),
        now,
    )
    .await;
    assert_eq!(progress_count(&dir), 1, "replay is never re-executed");
    let replay_ack = replay_acks.iter().find(|a| a.req_id == "rep-1").unwrap();
    assert_eq!(replay_ack, &first_ack);

    // Even after >64 genuine requests inside the 120s window evict `rep-1`
    // from `seen`, replaying `rep-1` still refuses re-execution.
    for i in 0..=MAX_ROLE_ACKS {
        let extra = RoleEnvelope::signed(
            format!("burst-{i}"),
            now,
            &rid,
            &role_key(&token),
            &RoleAction::Progress {
                text: format!("burst {i}"),
                progress_kind: Default::default(),
            },
        )
        .unwrap();
        let _ = push_and_drain(
            &core,
            &stage,
            &dir,
            &mut docs,
            &rid,
            serde_json::to_value(&extra).unwrap(),
            now,
        )
        .await;
    }
    let before = progress_count(&dir);
    let _ = push_and_drain(&core, &stage, &dir, &mut docs, &rid, signed_val, now).await;
    assert_eq!(
        progress_count(&dir),
        before,
        "evicted within-window req_id still never re-executes"
    );
}

#[tokio::test]
async fn a_rid_from_before_a_relaunch_is_refused_after_it() {
    let root = tmp("relaunch");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);

    let (old_rid, old_token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &old_token,
        RoleAction::Progress {
            text: "before relaunch".into(),
            progress_kind: Default::default(),
        },
    )
    .await
    .unwrap();
    assert_eq!(progress_count(&dir), 1);

    // Relaunch issues a fresh token and retires the old rid.
    let (new_rid, new_token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 2)
        .unwrap();
    assert_ne!(old_rid, new_rid);

    // A signed request from the old token on the old rid is ignored after relaunch.
    let now = crate::live::now_ms();
    let old_req = RoleEnvelope::signed(
        "after-relaunch-old",
        now,
        &old_rid,
        &role_key(&old_token),
        &RoleAction::Progress {
            text: "stale launch".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let mut doc = RoleReqDoc::default();
    doc.queue.push(serde_json::to_value(&old_req).unwrap());
    core.set_doc_named(&role_req_doc(&old_rid), serde_json::to_value(&doc).unwrap());
    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", now)
        .await
        .unwrap();
    assert_eq!(
        progress_count(&dir),
        1,
        "old rid request is refused after relaunch"
    );
    let (_, old_ack_val) = core.doc_named(&role_ack_doc(&old_rid)).unwrap();
    let old_acks: RoleAckDoc = serde_json::from_value(old_ack_val).unwrap();
    assert!(
        !old_acks
            .acks
            .iter()
            .any(|a| a.req_id == "after-relaunch-old"),
        "no ack is issued for retired rid"
    );

    // The new token's signed request on the new rid succeeds.
    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &new_token,
        RoleAction::Progress {
            text: "after relaunch".into(),
            progress_kind: Default::default(),
        },
    )
    .await
    .unwrap();
    assert_eq!(progress_count(&dir), 2);
}

#[tokio::test]
async fn a_record_without_k_is_treated_as_retired_and_relaunch_issues_a_fresh_token() {
    let root = tmp("no-k-retired");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let stage = stage_on(&core, &root, &dir).await;

    let legacy_token = "00112233445566778899aabbccddeeff";
    let legacy_rid = role_rid(legacy_token);
    let legacy_file = serde_json::json!({
        "schema": "backlot-role-docs/1",
        "next_seq": 1,
        "entries": {
            &legacy_rid: {
                "studio": "acme",
                "role": "actor-t1-c1",
                "terminal": "bl-acme-actor-t1-c1",
                "address": "host-b/t1",
                "launch_seq": 1,
                "ts_ms": 100
            }
        }
    });
    std::fs::write(
        dir.join("role-docs.json"),
        serde_json::to_vec(&legacy_file).unwrap(),
    )
    .unwrap();

    let mut docs = RoleDocs::load(&dir);
    assert!(docs.record(&legacy_rid).is_none());

    let now = crate::live::now_ms();
    let req = RoleEnvelope::signed(
        "legacy-1",
        now,
        &legacy_rid,
        &role_key(legacy_token),
        &RoleAction::Progress {
            text: "from pre-slice-6".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let mut doc = RoleReqDoc::default();
    doc.queue.push(serde_json::to_value(&req).unwrap());
    core.set_doc_named(
        &role_req_doc(&legacy_rid),
        serde_json::to_value(&doc).unwrap(),
    );
    crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", now)
        .await
        .unwrap();
    assert_eq!(progress_count(&dir), 0);
    assert!(core.doc_named(&role_ack_doc(&legacy_rid)).is_none());

    // Normal relaunch/resume path issues a fresh token with `k`, which works.
    let (_fresh_rid, fresh_token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", now)
        .unwrap();
    post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &fresh_token,
        RoleAction::Progress {
            text: "fresh launch".into(),
            progress_kind: Default::default(),
        },
    )
    .await
    .unwrap();
    assert_eq!(progress_count(&dir), 1);
}

#[tokio::test]
async fn role_docs_is_0600_and_neither_token_nor_k_leaks_anywhere() {
    let root = tmp("secrets-hygiene");
    let dir = crate::store::studio_dir(&root, "acme");
    seed(&dir);
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    let mut stage = stage_on(&core, &root, &dir).await;
    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();
    let k_hex = role_key_hex(&token);

    let role_docs_path = dir.join("role-docs.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&role_docs_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "role-docs.json must be mode 0600");
    }
    let role_docs_raw = std::fs::read_to_string(&role_docs_path).unwrap();
    assert!(role_docs_raw.contains(&k_hex), "role-docs.json stores k");
    assert!(
        !role_docs_raw.contains(&token),
        "role-docs.json never stores token"
    );

    // Exercise a signed deliver, status --json, and a bad-MAC refusal so both
    // ok acks and error acks exist.
    let report = root.join("report.md");
    std::fs::write(&report, "# done\n").unwrap();
    let deliver_action = to_action(
        &Cmd::Deliver {
            commits: Some("a..b".into()),
            report,
            checks: Vec::new(),
            usage: None,
            evidence: Vec::new(),
        },
        None,
    )
    .unwrap();
    post_drain_answer(&core, &stage, &dir, &mut docs, &token, deliver_action)
        .await
        .unwrap();

    let status_json = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &token,
        RoleAction::Status {
            json: true,
            all: false,
            full: false,
        },
    )
    .await
    .unwrap();

    let now = crate::live::now_ms();
    let bad = RoleEnvelope::new(
        "bad-1",
        now,
        &RoleAction::Progress {
            text: "bad".into(),
            progress_kind: Default::default(),
        },
    )
    .unwrap();
    let _ = push_and_drain(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        serde_json::to_value(&bad).unwrap(),
        now,
    )
    .await;

    // Reload cached state and build the Summary document.
    stage
        .cached
        .insert("acme".to_string(), crate::store::load_state(&dir).unwrap());
    let summary_json = serde_json::to_string(&stage.summary_view(&BTreeMap::new())).unwrap();
    let ledger = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let req_doc = core
        .doc_named(&role_req_doc(&rid))
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    let ack_doc = core
        .doc_named(&role_ack_doc(&rid))
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    let prompt_rendered = crate::prompts::render(
        crate::prompts::template(crate::reconcile::RoleKind::Actor),
        &BTreeMap::from([
            ("studio".into(), "acme".into()),
            ("role".into(), "actor-t1-c1".into()),
            ("studio_dir".into(), dir.display().to_string()),
        ]),
    );

    for (label, text) in [
        ("ledger", ledger.as_str()),
        ("summary", summary_json.as_str()),
        ("status --json", status_json.as_str()),
        ("bl.r doc", req_doc.as_str()),
        ("bl.a acks", ack_doc.as_str()),
        ("prompt", prompt_rendered.as_str()),
    ] {
        assert!(!text.contains(&token), "token leaked in {label}: {text}");
        assert!(!text.contains(&k_hex), "k leaked in {label}: {text}");
    }
}
