//! Stage-initiated supervisor trouble consult tests: rework and stuck triggers.

use std::fs;
use std::path::Path;

use backlot_model::event::{
    Cause, EventKind, LOOPING, NO_PROGRESS, STALLED, SupervisorConfig, Verdict,
};
use backlot_model::state::{StudioState, TaskStatus};
use backlot_model::testkit::{
    actor, cast, delivered, finding, reviewed, studio_kind, task_created,
};
use backlot_model::wanted::owed_consults;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::cli_testkit::{Scratch, scratch};
use crate::daemon::Stage;
use crate::store::{self, Pending};

pub(super) const STUDIO: &str = "acme-shop";

async fn serve_noop(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let _hello = reader.read_line().await.unwrap().unwrap();
    let hi = json!({
        "jsonrpc": "2.0", "id": 0,
        "result": {
            "generation": 1, "version": "fake-core 0.0", "framed": true,
            "core": {"id": "core-fake-1", "name": "fake-core"},
            "methods": ["terminal.list", "terminal.send"], "features": [],
        }
    });
    write.write_all(format!("{hi}\n").as_bytes()).await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let req: Value = serde_json::from_slice(&frame.payload).unwrap();
        let body = json!({ "jsonrpc": "2.0", "id": req["id"], "result": {} });
        write
            .write_all(&Frame::data(0, serde_json::to_vec(&body).unwrap()).encode())
            .await
            .unwrap();
    }
}

pub(super) async fn make_stage() -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(serve_noop(core_side));
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    Stage::for_test(client)
}

pub(super) fn append_ev(dir: &Path, role: &str, kind: EventKind) -> u64 {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq
}

fn studio_with_sup_kind(consult_cap: u32, rework_cap: u32) -> EventKind {
    let mut kind = studio_kind();
    let EventKind::StudioCreated {
        roles,
        rework_cap: cap,
        ..
    } = &mut kind
    else {
        unreachable!()
    };
    *cap = rework_cap;
    roles.supervisor = Some(SupervisorConfig {
        actor: actor("sup"),
        consult_cap,
        review: Default::default(),
    });
    kind
}

pub(super) fn seed_sup_studio(dir: &Path, consult_cap: u32, rework_cap: u32) {
    fs::create_dir_all(dir.join("req")).unwrap();
    fs::create_dir_all(dir.join("plan")).unwrap();
    fs::create_dir_all(dir.join("reports")).unwrap();
    fs::create_dir_all(dir.join("attention")).unwrap();
    fs::write(dir.join("req/v1.md"), "spec\n").unwrap();
    fs::write(dir.join("plan/acceptance.md"), "- pass checks\n").unwrap();
    fs::write(dir.join("reports/t1-d1.md"), "delivery report\n").unwrap();

    append_ev(dir, "user", studio_with_sup_kind(consult_cap, rework_cap));
    append_ev(
        dir,
        "producer",
        EventKind::ReqVersion {
            version: 1,
            file: "req/v1.md".into(),
            summary: "v1".into(),
        },
    );
    append_ev(dir, "director", task_created("t1", "feature", 1));
    append_ev(dir, "director", cast("t1", "actor-a", "a"));
}

pub(super) fn attention_ev(role: &str, reason: &str, detail: &str) -> EventKind {
    EventKind::AttentionRaised {
        role: role.into(),
        reason: reason.into(),
        detail: detail.into(),
        needs_user: false,
        account: None,
        reset_at_ms: None,
    }
}

pub(super) fn studio_dir(sc: &Scratch) -> std::path::PathBuf {
    sc.dir.join("studios").join(STUDIO)
}

pub(super) async fn run_deliver(stage: &Stage, dir: &Path, now_ms: u64) -> StudioState {
    let before = store::load_state(dir).unwrap();
    stage
        .deliver(STUDIO, dir, &before, &[], now_ms)
        .await
        .unwrap();
    store::load_state(dir).unwrap()
}

pub(super) fn run_deliver_sync(dir: &Path, now_ms: u64) -> StudioState {
    crate::link::runtime().unwrap().block_on(async {
        let stage = make_stage().await;
        run_deliver(&stage, dir, now_ms).await
    })
}

#[tokio::test]
async fn rework_queues_one_consult_with_context_and_director_copy_and_skips_at_cap() {
    let sc = scratch().0;
    let dir = studio_dir(&sc);
    fs::create_dir_all(&dir).unwrap();
    seed_sup_studio(&dir, 2, 1);

    append_ev(&dir, "actor-t1-c1", delivered("t1", 1, "a", 1));
    let rev_seq = append_ev(
        &dir,
        "director",
        reviewed(
            "t1",
            1,
            Verdict::ChangesRequested,
            vec![finding("f1", Cause::DeliveryDefect)],
        ),
    );
    fs::write(
        dir.join(format!("reports/{rev_seq}-findings-review.json")),
        "[{\"id\":\"f1\"}]\n",
    )
    .unwrap();

    let stage = make_stage().await;
    let state = run_deliver(&stage, &dir, 10_000).await;

    let consults: Vec<_> = state
        .messages
        .iter()
        .filter(|m| m.purpose.as_deref() == Some("consult"))
        .collect();
    assert_eq!(consults.len(), 1, "{consults:?}");
    let c = consults[0];
    assert_eq!(c.from, "stage");
    assert_eq!(c.to, "supervisor");
    assert_eq!(c.for_role.as_deref(), Some("actor-t1-c1"));
    assert_eq!(c.source_seq, Some(rev_seq));

    let body = fs::read_to_string(dir.join(c.file.as_deref().unwrap())).unwrap();
    for want in [
        "t1",
        "title t1",
        "plan/acceptance.md",
        "a..b",
        "conclusion on t1 d1",
        "f1",
        &format!("{rev_seq}-findings-review.json"),
        "concrete next step",
        "backlot tell actor-t1-c1 --answer",
    ] {
        assert!(body.contains(want), "body misses `{want}`:\n{body}");
    }

    assert!(
        state
            .messages
            .iter()
            .any(|m| m.to == "director" && m.source_seq == Some(c.seq)),
        "expected consult-copy to director: {:?}",
        state.messages
    );

    let again = run_deliver(&stage, &dir, 11_000).await;
    assert_eq!(
        again
            .messages
            .iter()
            .filter(|m| m.purpose.as_deref() == Some("consult"))
            .count(),
        1
    );

    append_ev(
        &dir,
        "supervisor",
        EventKind::MessageQueued {
            to: "actor-t1-c1".into(),
            file: Some("messages/ans.md".into()),
            purpose: Some("consult-answer".into()),
            source_seq: Some(c.seq),
            about: None,
            for_role: None,
            prompt: None,
        },
    );
    append_ev(&dir, "actor-t1-c1", delivered("t1", 2, "a", 1));
    append_ev(
        &dir,
        "director",
        reviewed("t1", 2, Verdict::ChangesRequested, vec![]),
    );
    let after_cap = run_deliver(&stage, &dir, 12_000).await;
    assert_eq!(after_cap.tasks["t1"].status, TaskStatus::AtCap);
    assert_eq!(
        after_cap
            .messages
            .iter()
            .filter(|m| m.purpose.as_deref() == Some("consult"))
            .count(),
        1
    );
}

#[tokio::test]
async fn stuck_attentions_trigger_for_actors_and_director_only() {
    let sc = scratch().0;
    let dir = studio_dir(&sc);
    fs::create_dir_all(&dir).unwrap();
    seed_sup_studio(&dir, 2, 2);
    append_ev(&dir, "actor-t1-c1", delivered("t1", 1, "a", 1));

    append_ev(&dir, "stage", attention_ev("producer", STALLED, "idle"));
    append_ev(&dir, "stage", attention_ev("writer", LOOPING, "loops"));
    append_ev(
        &dir,
        "stage",
        attention_ev("supervisor", NO_PROGRESS, "idle"),
    );
    append_ev(
        &dir,
        "stage",
        attention_ev("actor-t1-c1", "permission prompt", "Bash: ls"),
    );

    let stage = make_stage().await;
    let ignored_state = run_deliver(&stage, &dir, 10_000).await;
    assert!(owed_consults(&ignored_state).is_empty());

    let mut seqs = Vec::new();
    for (tid, reason) in [("t1", STALLED), ("t2", LOOPING), ("t3", NO_PROGRESS)] {
        if tid != "t1" {
            append_ev(&dir, "director", task_created(tid, "feature", 1));
            append_ev(&dir, "director", cast(tid, "actor-a", "a"));
        }
        let aseq = append_ev(
            &dir,
            "stage",
            attention_ev(
                &format!("actor-{tid}-c1"),
                reason,
                &format!("stuck: {reason}"),
            ),
        );
        seqs.push((format!("actor-{tid}-c1"), reason, aseq));
    }
    let dir_seq = append_ev(
        &dir,
        "stage",
        attention_ev("director", LOOPING, "repeating verdict command"),
    );
    seqs.push(("director".into(), LOOPING, dir_seq));

    let state = run_deliver(&stage, &dir, 12_000).await;
    let consults: Vec<_> = state
        .messages
        .iter()
        .filter(|m| m.purpose.as_deref() == Some("consult"))
        .collect();
    assert_eq!(consults.len(), 4, "{consults:?}");

    for (role, reason, aseq) in &seqs {
        let c = consults
            .iter()
            .find(|m| m.source_seq == Some(*aseq))
            .unwrap_or_else(|| panic!("missing consult for {role} ({reason}) #{aseq}"));
        assert_eq!(c.from, "stage");
        assert_eq!(c.for_role.as_deref(), Some(role.as_str()));
        let body = fs::read_to_string(dir.join(c.file.as_deref().unwrap())).unwrap();
        assert!(body.contains(reason), "{body}");
        assert!(body.contains(&format!("attention/{aseq}.txt")), "{body}");
        assert!(body.contains("concrete next step"), "{body}");
        if role == "actor-t1-c1" {
            assert!(body.contains("a..b"), "{body}");
            assert!(body.contains("plan/acceptance.md"), "{body}");
        }
        if role == "director" {
            assert!(
                !state.messages.iter().any(|m| m.to == "director"
                    && m.source_seq == Some(c.seq)
                    && m.purpose.is_none()),
                "director consult should not copy director"
            );
        } else {
            assert!(
                state
                    .messages
                    .iter()
                    .any(|m| m.to == "director" && m.source_seq == Some(c.seq)),
                "actor stuck consult should copy director"
            );
        }
    }
}

/// The director has no task, so the per-task cap never reached it: a
/// director that keeps stalling was asked about without bound. Its stage
/// consults stop at `STAGE_CONSULT_CAP` too, even when each is answered.
#[tokio::test]
async fn director_stuck_consults_stop_at_the_cap() {
    let sc = scratch().0;
    let dir = studio_dir(&sc);
    fs::create_dir_all(&dir).unwrap();
    seed_sup_studio(&dir, 2, 2);
    let stage = make_stage().await;
    let cap = backlot_model::wanted::STAGE_CONSULT_CAP;
    for k in 0..cap + 2 {
        append_ev(
            &dir,
            "stage",
            attention_ev("director", STALLED, &format!("idle round {k}")),
        );
        let state = run_deliver(&stage, &dir, 20_000 + u64::from(k) * 1_000).await;
        for c in owed_consults(&state) {
            append_ev(
                &dir,
                "supervisor",
                EventKind::MessageQueued {
                    to: "director".into(),
                    file: Some(format!("messages/dir-ans-{}.md", c.seq)),
                    purpose: Some("consult-answer".into()),
                    source_seq: Some(c.seq),
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            );
        }
    }
    let state = store::load_state(&dir).unwrap();
    let asked = state
        .messages
        .iter()
        .filter(|m| {
            m.from == "stage"
                && m.purpose.as_deref() == Some("consult")
                && m.for_role.as_deref() == Some("director")
        })
        .count() as u32;
    assert_eq!(asked, cap, "director stage consults must stop at the cap");
}
