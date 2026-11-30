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
    MAX_ROLE_BODY_BYTES, ROLE_REQ_SCHEMA, RoleAckDoc, RoleAction, RoleEnvelope, RoleReqDoc,
    role_ack_doc, role_req_doc,
};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};

use crate::args::Cmd;
use crate::cli::{Env, Fail};
use crate::daemon::Stage;
use crate::role_client::{RoleLink, new_req_id};
use crate::role_docs::RoleDocs;
use crate::role_map::{run_action, to_action};
use crate::server_fake_core::FakeHcCore;
use crate::test_support::TestDir;

const MACHINE: &str = "host-b";
const BASE: &str = "/home/user/.local/state/backlot/remote/acme/";

fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-role-docs-{name}"))
}

fn actor() -> ActorIdentity {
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
fn seed_with(dir: &Path, machine: Option<&str>) {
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
        }],
        rework_cap: 2,
        stall_limit_s: 600,
        nudge_after_s: 180,
        escalate_after_s: 600,
        check_env: Vec::new(),
        checks: Vec::new(),
        task_budget_s: None,
        limits: Default::default(),
        max_actors: backlot_model::event::default_max_actors(),
        push: Default::default(),
        design_gate: backlot_model::event::DesignGate::Off,
        machine: machine.map(String::from),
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

fn seed(dir: &Path) {
    seed_with(dir, Some(MACHINE));
}

fn role_env(token: &str, core_socket: &Path) -> Env {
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

fn endpoint(core: &FakeHcCore) -> Endpoint {
    Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: PathBuf::from("/tmp/fake"),
        config: PathBuf::from("/tmp/fake/config.toml"),
    })
}

async fn stage_on(core: &FakeHcCore, base: &Path, dir: &Path) -> Stage {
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

async fn link(core: &FakeHcCore, rid: &str) -> RoleLink {
    let client = Client::connect(&endpoint(core), None)
        .await
        .expect("connect the fake core");
    RoleLink {
        rid: rid.to_string(),
        client,
    }
}

/// Post `action` as the role (no wait), then drain the hub, then read the
/// answer back.
async fn post_drain_answer(
    core: &FakeHcCore,
    stage: &Stage,
    dir: &Path,
    docs: &mut RoleDocs,
    rid: &str,
    action: RoleAction,
) -> Result<String, Fail> {
    let link = link(core, rid).await;
    let envelope = RoleEnvelope::new(new_req_id(), crate::live::now_ms(), &action).unwrap();
    link.append(&envelope)
        .await
        .map_err(|e| Fail::refused(e.message().to_string()))?;
    crate::role_consume::drain_studio(stage, docs, dir, "acme", crate::live::now_ms())
        .await
        .unwrap();
    let (_, ack_val) = core.doc_named(&role_ack_doc(rid)).expect("an answer doc");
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
    let (rid, token) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);
    let env = role_env(&token, &core.socket);

    let report = root.join("report.md");
    std::fs::write(&report, "# delivery\n\nall green\n").unwrap();

    let cmd = Cmd::Deliver {
        commits: Some("aaa..bbb".into()),
        report,
        checks: Vec::new(),
        usage: None,
    };
    let action = to_action(&env, &cmd).unwrap();

    let answer = post_drain_answer(&core, &stage, &dir, &mut docs, &rid, action)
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
    let (rid, _token) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);

    let p = post_drain_answer(
        &core,
        &stage,
        &dir,
        &mut docs,
        &rid,
        RoleAction::Progress {
            text: "step one done".into(),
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
        &rid,
        RoleAction::Tell {
            role: "director".into(),
            text: "here is my note".into(),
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
        &rid,
        RoleAction::Ask {
            text: "may I proceed?".into(),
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
        &rid,
        RoleAction::Status {
            json: true,
            all: false,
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
    let (rid, _token) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);

    let now = crate::live::now_ms();
    let envelope = RoleEnvelope::new(
        "dup-1",
        now,
        &RoleAction::Progress {
            text: "once".into(),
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
    assert!(acks.acks.iter().any(|a| a.req_id == "dup-1"), "answered");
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
    let (rid, _) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);

    let now = crate::live::now_ms();
    let old = now - 10 * 60 * 1000;
    assert!(validate_timestamp(old, now).is_err());
    let envelope = RoleEnvelope::new(
        "expired-1",
        old,
        &RoleAction::Progress {
            text: "too late".into(),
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
    let (rid, token) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);
    let env = role_env(&token, &core.socket);

    let report = root.join("big.md");
    std::fs::write(&report, "x".repeat(MAX_ROLE_BODY_BYTES + 1)).unwrap();
    let cmd = Cmd::Deliver {
        commits: Some("a..b".into()),
        report,
        checks: Vec::new(),
        usage: None,
    };
    let err = to_action(&env, &cmd).unwrap_err();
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
    let (rid, _token) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);
    let link = link(&core, &rid).await;

    let action = RoleAction::Progress {
        text: "waiting".into(),
    };
    let err = run_action(&link, action, std::time::Duration::from_millis(200))
        .await
        .unwrap_err();
    assert!(
        err.message().contains("the hub has not answered"),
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
    let rogue = "0123456789ab";
    let envelope = RoleEnvelope::new(
        "rogue-1",
        crate::live::now_ms(),
        &RoleAction::Progress {
            text: "from nowhere".into(),
        },
    )
    .unwrap();
    let mut doc = RoleReqDoc::default();
    doc.queue.push(serde_json::to_value(&envelope).unwrap());
    core.set_doc_named(&role_req_doc(rogue), serde_json::to_value(&doc).unwrap());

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
    let (rid, token) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);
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
    let (rid, token) = docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1);
    let env = role_env(&token, &core.socket);

    let report = root.join("report.md");
    std::fs::write(&report, "# done\n").unwrap();
    let action = to_action(
        &env,
        &Cmd::Deliver {
            commits: Some("a..b".into()),
            report,
            checks: Vec::new(),
            usage: None,
        },
    )
    .unwrap();
    post_drain_answer(&core, &stage, &dir, &mut docs, &rid, action)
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

    let (rid, _token) = {
        let mut docs = RoleDocs::load(&dir);
        docs.issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
    };

    // The role appends while no stage is running.
    let link = link(&core, &rid).await;
    let envelope = RoleEnvelope::new(
        new_req_id(),
        crate::live::now_ms(),
        &RoleAction::Progress {
            text: "buffered".into(),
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
