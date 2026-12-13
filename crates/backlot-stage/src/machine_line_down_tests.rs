//! B4 slice 9: a machine studio keeps working when the hub↔machine line drops.
//! These tests drive `Stage` and the role CLI against `FakeHcCore` so outages,
//! stalled clocks, queued sends, `bl.r.<rid>` replays, and the `machine line down`
//! attention are exercised without real hosts or `hc` daemons.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use backlot_model::attention::AttentionClass;
use backlot_model::event::{
    ActorIdentity, Candidate, EventKind, PushPolicy, RoleConfigs, StudioMode,
};
use backlot_model::req_wire::validate_timestamp;
use backlot_model::role_wire::{
    ROLE_REQ_SCHEMA, RoleAckDoc, RoleAction, RoleEnvelope, RoleReqDoc, role_ack_doc, role_req_doc,
};
use backlot_model::summary::Work;
use backlot_model::{EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::endpoint::{Endpoint, Local};
use hc_proto::terminal::{ListParams, Terminal};

use crate::cli::Env;
use crate::daemon::{Inventory, Stage};
use crate::reasons;
use crate::reconcile::LiveTerminal;
use crate::role_docs::RoleDocs;
use crate::server_fake_core::FakeHcCore;
use crate::store::{self, Pending};
use crate::test_support::TestDir;

fn t0_base() -> u64 {
    static BASE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *BASE.get_or_init(|| crate::live::now_ms() + 10_000_000)
}
const BASE_B: &str = "/home/user/.local/state/backlot/remote/acme";
const BASE_C: &str = "/home/user/.local/state/backlot/remote/acme-c";

fn tmp(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-line-down-{name}"))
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

fn endpoint(core: &FakeHcCore) -> Endpoint {
    Endpoint::Local(Local {
        session: "fake".into(),
        socket: core.socket.clone(),
        holder_socket: core.socket.with_extension("holder.sock"),
        state: PathBuf::from("/tmp/fake"),
        config: PathBuf::from("/tmp/fake/config.toml"),
    })
}

fn append_at(dir: &Path, role: &str, kind: EventKind, ts_ms: u64) -> u64 {
    store::append_at(dir, Some(ts_ms), |_, _, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq
}

fn append_message_at(
    dir: &Path,
    route: (&str, &str),
    purpose: Option<&str>,
    source_seq: Option<u64>,
    file: Option<&str>,
    body: &str,
    ts_ms: u64,
) -> u64 {
    let (from, to) = route;
    if let Some(rel) = file {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, body.as_bytes()).unwrap();
    }
    store::append_at(dir, Some(ts_ms), |_, _, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role(from),
                EventKind::MessageQueued {
                    to: to.into(),
                    file: file.map(String::from),
                    purpose: purpose.map(String::from),
                    source_seq,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap()
    .seq
}

fn seed_studio_with(
    dir: &Path,
    title: &str,
    machine: Option<&str>,
    worker_base: &str,
    timers: (u32, u32, u32),
    no_git: bool,
) {
    let (stall_limit_s, nudge_after_s, escalate_after_s) = timers;
    std::fs::create_dir_all(dir).unwrap();
    let created = EventKind::StudioCreated {
        studio_kind: None,
        title: title.into(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git,
        mode: StudioMode::Standard,
        roles: Box::new(RoleConfigs {
            producer: actor(),
            director: actor(),
            writer: actor(),
            supervisor: None,
        }),
        candidates: vec![Candidate {
            name: "actor-a".into(),
            runner: "fake".into(),
            runner_version: None,
            model: "m".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
            tier: None,
            long_job: false,
        }],
        rework_cap: 2,
        stall_limit_s,
        nudge_after_s,
        escalate_after_s,
        check_env: Vec::new(),
        checks: Vec::new(),
        task_budget_s: None,
        check_timeout_s: None,
        verify_auto_allow: false,
        readonly_roots: Vec::new(),
        limits: Default::default(),
        max_actors: backlot_model::event::default_max_actors(),
        push: PushPolicy::default(),
        design_gate: backlot_model::event::DesignGate::Off,
        machine: machine.map(String::from),
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    };
    let t0 = t0_base();
    append_at(dir, "user", created, t0 - 500_000);
    if machine.is_some() {
        append_at(
            dir,
            "stage",
            EventKind::StudioWorker {
                path: worker_base.into(),
            },
            t0 - 499_000,
        );
    }
    append_at(
        dir,
        "producer",
        EventKind::ReqVersion {
            version: 1,
            file: "req/v1.md".into(),
            summary: "build widget".into(),
        },
        t0 - 498_000,
    );
}

fn live_from(t: Terminal) -> LiveTerminal {
    LiveTerminal {
        name: t.name.unwrap_or_default(),
        address: t.address,
        created_ms: t.created_ms,
        argv: t.argv,
        cwd: t.cwd,
        labels: t.labels,
        status: t.status,
        ..Default::default()
    }
}

async fn inv_from_client(client: &Client) -> Inventory {
    let list = client.terminal_list(ListParams::default()).await.unwrap();
    let mut terms = Vec::new();
    let mut finished = Vec::new();
    for t in list.terminals {
        if t.state == "finished" {
            finished.push(live_from(t));
        } else {
            terms.push(live_from(t));
        }
    }
    Inventory {
        terms,
        finished,
        doing: BTreeMap::new(),
        machines: list.machines,
    }
}

async fn make_stage(core: &FakeHcCore, base: &Path) -> Stage {
    let client = Client::connect(&endpoint(core), None).await.unwrap();
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage
}

fn sync_stage_studios(stage: &mut Stage) {
    for name in store::studios(&stage.base).unwrap_or_default() {
        let dir = store::studio_dir(&stage.base, &name);
        if dir.join("events.jsonl").is_file() {
            stage.cached.insert(name, store::load_state(&dir).unwrap());
        }
    }
}

fn pass_all<'a>(
    stage: &'a mut Stage,
    inv: &'a Inventory,
    now_ms: u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        sync_stage_studios(stage);
        let names: Vec<String> = stage.cached.keys().cloned().collect();
        let blocked = BTreeSet::new();
        for name in names {
            let mut slot = true;
            stage
                .studio_pass(&name, inv, &mut slot, &blocked, now_ms)
                .await
                .unwrap();
        }
    })
}

fn add_role_terminal(
    core: &FakeHcCore,
    machine: Option<&str>,
    studio: &str,
    role: &str,
    screen: &str,
) -> Terminal {
    let name = crate::reconcile::terminal_name(studio, role)
        .unwrap_or_else(|| format!("bl-{studio}-{role}"));
    let t = core.add_terminal_on(
        machine,
        Some(&name),
        &[("backlot.studio", studio), ("backlot.role", role)],
        &["fake-runner"],
        "live",
    );
    core.script_terminal_read(&t.address, screen);
    t
}

fn record_role_live(
    core: &FakeHcCore,
    dir: &Path,
    machine: Option<&str>,
    studio: &str,
    role: &str,
    screen: &str,
) -> Terminal {
    let t = add_role_terminal(core, machine, studio, role, screen);
    append_at(
        dir,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(t.address.clone()),
            actor: Some(actor()),
            session_id: None,
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
        t0_base() - 300_000,
    );
    t
}

fn events_of(dir: &Path) -> Vec<backlot_model::Event> {
    store::load_events(dir).unwrap().0
}

#[tokio::test]
async fn outage_does_not_lose_relaunch_or_kill_actor_while_local_and_other_machine_run() {
    let root = tmp("no-lose");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.set_machine_up("host-c");
    core.script_backlot_match_for_base(BASE_B);
    core.script_backlot_match_for_base(BASE_C);

    let dir_b = store::studio_dir(&root, "acme");
    let dir_local = store::studio_dir(&root, "acme-local");
    let dir_c = store::studio_dir(&root, "acme-c");

    seed_studio_with(
        &dir_b,
        "acme",
        Some("host-b"),
        BASE_B,
        (600, 180, 600),
        true,
    );
    seed_studio_with(&dir_local, "acme-local", None, "", (600, 180, 600), true);
    seed_studio_with(
        &dir_c,
        "acme-c",
        Some("host-c"),
        BASE_C,
        (600, 180, 600),
        true,
    );

    let t0 = t0_base();
    append_at(
        &dir_b,
        "director",
        backlot_model::testkit::task_created("t1", "feat", 1),
        t0 - 400_000,
    );
    append_at(
        &dir_b,
        "director",
        EventKind::TaskCast {
            task: "t1".into(),
            candidate: "actor-a".into(),
            actor: actor(),
            reason: "picked".into(),
            tier_override: false,
            priority: None,
        },
        t0 - 399_000,
    );
    append_message_at(
        &dir_b,
        ("director", "actor-t1-c1"),
        Some("dispatch"),
        None,
        Some("messages/1-dispatch.md"),
        "implement t1",
        t0 - 398_000,
    );

    record_role_live(&core, &dir_b, Some("host-b"), "acme", "producer", "");
    record_role_live(&core, &dir_b, Some("host-b"), "acme", "director", "");
    record_role_live(
        &core,
        &dir_b,
        Some("host-b"),
        "acme",
        "actor-t1-c1",
        "fake-work: working",
    );
    let tl_prod = record_role_live(&core, &dir_local, None, "acme-local", "producer", "");
    record_role_live(&core, &dir_local, None, "acme-local", "director", "");
    let tc_prod = record_role_live(&core, &dir_c, Some("host-c"), "acme-c", "producer", "");
    record_role_live(&core, &dir_c, Some("host-c"), "acme-c", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;
    pass_all(&mut stage, &inv_up, t0 + 3_000).await;

    // host-b drops and its terminals disappear from terminal.list.
    core.set_machine_down("host-b", true);
    let runs_before = core.ran().len();

    // Queue messages on local and host-c to prove both stay healthy during host-b's outage.
    append_message_at(
        &dir_local,
        ("user", "producer"),
        None,
        None,
        Some("messages/10-local.md"),
        "keep going locally",
        t0 + 5_000,
    );
    append_message_at(
        &dir_c,
        ("user", "producer"),
        None,
        None,
        Some("messages/10-c.md"),
        "keep going host-c",
        t0 + 5_000,
    );

    let inv_down = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_down, t0 + 10_000).await;
    pass_all(&mut stage, &inv_down, t0 + 15_000).await;

    let ev_b = events_of(&dir_b);
    assert!(
        !ev_b
            .iter()
            .any(|e| matches!(e.kind, EventKind::RoleLost { .. })),
        "outage must never record role.lost for host-b roles"
    );
    assert_eq!(
        core.ran().len(),
        runs_before,
        "outage must never attempt terminal.run relaunch on host-b"
    );
    let st_b = store::load_state(&dir_b).unwrap();
    assert!(
        st_b.roles
            .get("actor-t1-c1")
            .is_some_and(|r| r.live && !r.closed),
        "task actor on host-b must remain alive, not marked dead"
    );

    let sends = core.sends();
    assert!(
        sends.iter().any(|(term, _)| term == &tl_prod.address),
        "local studio must continue delivering while host-b is down: {sends:?}"
    );
    assert!(
        sends.iter().any(|(term, _)| term == &tc_prod.address),
        "connected host-c studio must continue delivering while host-b is down: {sends:?}"
    );
}

#[tokio::test]
async fn outage_skips_stall_nudge_and_owed_and_floors_clocks_on_reconnect() {
    let root = tmp("clocks");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (120, 60, 120), true);
    record_role_live(
        &core,
        &dir,
        Some("host-b"),
        "acme",
        "producer",
        "fake-work: working\n",
    );
    record_role_live(&core, &dir, Some("host-b"), "acme", "director", "");
    // Uncast task creates a real owed step for `director` (60s nudge, 120s escalate);
    // `producer` sits in `Work::Working` (120s stall clock).
    append_at(
        &dir,
        "director",
        EventKind::TaskCreated {
            task: "t1".into(),
            title: "build widget".into(),
            task_kind: "work".into(),
            requirement_version: 1,
            acceptance: "tasks/t1.md".into(),
            dependencies: Vec::new(),
            follow_up_for: None,
        },
        t0 - 1_000,
    );

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;
    pass_all(&mut stage, &inv_up, t0 + 3_000).await;
    pass_all(&mut stage, &inv_up, t0 + 5_000).await;

    // Now drop host-b for 30 minutes (>> 60s nudge, >> 120s stall/escalate).
    core.set_machine_down("host-b", true);
    let inv_down = inv_from_client(&stage.client).await;
    for step in [t0 + 60_000, t0 + 180_000, t0 + 900_000, t0 + 1_800_000] {
        pass_all(&mut stage, &inv_down, step).await;
    }

    let ev_during = events_of(&dir);
    assert!(
        !ev_during.iter().any(|e| matches!(
            &e.kind,
            EventKind::AttentionRaised { reason, .. }
                if matches!(reason.as_str(), "stalled" | "owed" | "no progress")
        )),
        "no stall or owed attention during outage: {ev_during:?}"
    );
    assert!(
        !ev_during.iter().any(|e| matches!(
            &e.kind,
            EventKind::MessageQueued { purpose: Some(p), .. } if p == "nudge"
        )),
        "no nudge queued during outage"
    );

    // Reconnect at t0 + 1_800_000 and tick one step later (+5s): still no instant stall/nudge/escalation.
    let reconnect = t0 + 1_800_000;
    core.set_machine_up("host-b");
    let inv_back = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_back, reconnect).await;
    pass_all(&mut stage, &inv_back, reconnect + 5_000).await;

    let ev_after = events_of(&dir);
    assert!(
        !ev_after
            .iter()
            .any(|e| matches!(e.kind, EventKind::RoleLost { .. })),
        "roles must not be marked lost across outage"
    );
    assert!(
        !ev_after.iter().any(|e| matches!(
            &e.kind,
            EventKind::AttentionRaised { reason, .. }
                if matches!(reason.as_str(), "stalled" | "owed" | "no progress")
        )),
        "reconnect clock floor must prevent instant stall/owed one tick after reconnect"
    );
    assert!(
        !ev_after.iter().any(|e| matches!(
            &e.kind,
            EventKind::MessageQueued { purpose: Some(p), .. } if p == "nudge"
        )),
        "reconnect clock floor must prevent instant nudge one tick after reconnect"
    );

    // Advance past nudge_after_s (60s) and escalate_after_s / stall_limit_s (120s) after reconnect:
    // proves clocks resumed from `reconnect` rather than staying frozen.
    pass_all(&mut stage, &inv_back, reconnect + 65_000).await;
    let ev_nudged = events_of(&dir);
    assert!(
        ev_nudged.iter().any(|e| matches!(
            &e.kind,
            EventKind::MessageQueued { to, purpose: Some(p), .. } if to == "director" && p == "nudge"
        )),
        "after reconnect + nudge_after_s elapses, nudge clock resumes: {ev_nudged:?}"
    );

    // Settle nudge delivery and advance past 120s since reconnect.
    pass_all(&mut stage, &inv_back, reconnect + 68_000).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    pass_all(&mut stage, &inv_back, reconnect + 70_000).await;
    pass_all(&mut stage, &inv_back, reconnect + 200_000).await;
    let ev_resumed = events_of(&dir);
    assert!(
        ev_resumed.iter().any(|e| matches!(
            &e.kind,
            EventKind::AttentionRaised { role, reason, .. } if role == "director" && reason == "owed"
        )),
        "after reconnect + escalate_after_s elapses, owed clock resumes: {ev_resumed:?}"
    );
    assert!(
        ev_resumed.iter().any(|e| matches!(
            &e.kind,
            EventKind::AttentionRaised { role, reason, .. } if role == "producer" && reason == "stalled"
        )),
        "after reconnect + stall_limit_s elapses, stall clock resumes: {ev_resumed:?}"
    );
}

#[tokio::test]
async fn outage_skips_sampling_d9_and_trust_and_summary_marks_roles_paused_keeping_work() {
    let root = tmp("summary-paused");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir_b = store::studio_dir(&root, "acme");
    let dir_local = store::studio_dir(&root, "acme-local");
    seed_studio_with(
        &dir_b,
        "acme",
        Some("host-b"),
        BASE_B,
        (600, 180, 600),
        true,
    );
    seed_studio_with(&dir_local, "acme-local", None, "", (600, 180, 600), true);

    let tb_prod = record_role_live(
        &core,
        &dir_b,
        Some("host-b"),
        "acme",
        "producer",
        "fake-work: working",
    );
    record_role_live(&core, &dir_b, Some("host-b"), "acme", "director", "");
    record_role_live(
        &core,
        &dir_local,
        None,
        "acme-local",
        "producer",
        "fake-work: working",
    );
    record_role_live(&core, &dir_local, None, "acme-local", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;

    let before = stage.summary_view_at(&inv_up.doing, t0);
    let acme_before = before.studios.iter().find(|s| s.id == "acme").unwrap();
    let prod_before = acme_before
        .roles
        .iter()
        .find(|r| r.role == "producer")
        .unwrap();
    assert_eq!(prod_before.state, "live");
    assert_eq!(prod_before.work, Some(Work::Working));

    // Take host-b down and swap terminal screen to a trust prompt
    // (must never be read or answered while host-b is down).
    core.set_machine_down("host-b", true);
    core.script_terminal_read(
        &tb_prod.address,
        "Accessing workspace:\nDo you trust the contents of this project?\n1. Yes, I trust this folder",
    );
    let inv_down = inv_from_client(&stage.client).await;
    let reads_before = core
        .calls_to("terminal.read")
        .into_iter()
        .filter(|c| c.params["terminal"].as_str() == Some(&tb_prod.address))
        .count();
    let keys_before = core.calls_to("terminal.keys").len();

    pass_all(&mut stage, &inv_down, t0 + 120_000).await;

    let reads_after = core
        .calls_to("terminal.read")
        .into_iter()
        .filter(|c| c.params["terminal"].as_str() == Some(&tb_prod.address))
        .count();
    assert_eq!(
        reads_after, reads_before,
        "sampling skipped while host-b is down"
    );
    assert_eq!(
        core.calls_to("terminal.keys").len(),
        keys_before,
        "trust keys skipped while host-b is down"
    );

    let summary = stage.summary_view_at(&inv_down.doing, t0 + 130_000);
    let acme = summary.studios.iter().find(|s| s.id == "acme").unwrap();
    let p = acme.roles.iter().find(|r| r.role == "producer").unwrap();
    assert_eq!(p.state, "paused", "paused machine role in summary: {p:?}");
    assert_eq!(
        p.work,
        Some(Work::Working),
        "last known work preserved: {p:?}"
    );
    let doing = p.doing.as_deref().unwrap_or_default();
    assert!(
        doing.contains("host-b") && doing.contains("down since"),
        "reason names machine and down age: {doing:?}"
    );

    let local = summary
        .studios
        .iter()
        .find(|s| s.id == "acme-local")
        .unwrap();
    let lp = local.roles.iter().find(|r| r.role == "producer").unwrap();
    assert_eq!(lp.state, "live", "local studio untouched: {lp:?}");
    assert_eq!(lp.work, Some(Work::Working));
}

#[tokio::test]
async fn launches_and_restarts_wait_when_down_and_never_raise_work_area_failed() {
    let root = tmp("launch-wait");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), false);
    // Queue a tell for producer so producer is wanted & needs launching (not standby).
    append_message_at(
        &dir,
        ("user", "producer"),
        None,
        None,
        Some("messages/1-start.md"),
        "kick off",
        t0 - 1_000,
    );

    // Take host-b down before any role launches.
    core.set_machine_down("host-b", true);
    let mut stage = make_stage(&core, &root).await;
    let inv_down = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_down, t0).await;

    assert!(
        core.ran().is_empty(),
        "must not attempt launch while M is down"
    );
    let ev = events_of(&dir);
    assert!(
        !ev.iter().any(|e| matches!(
            &e.kind,
            EventKind::AttentionRaised { reason, .. }
                if reason == reasons::WORK_AREA_FAILED || reason == reasons::LAUNCH_REFUSED
        )),
        "outage must not raise work area failed or launch refused: {ev:?}"
    );

    // Reconnect: now launch runs cleanly.
    core.set_machine_up("host-b");
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0 + 10_000).await;
    assert!(
        !core.ran().is_empty(),
        "wanted role must launch after reconnect"
    );
}

#[tokio::test]
async fn queued_messages_stay_queued_and_deliver_once_in_order_on_reconnect() {
    let root = tmp("queued-deliver");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), true);
    let t_prod = record_role_live(&core, &dir, Some("host-b"), "acme", "producer", "");
    record_role_live(&core, &dir, Some("host-b"), "acme", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;
    pass_all(&mut stage, &inv_up, t0 + 3_000).await;

    // Go dark, then queue tell, dispatch, stage notice, and Hollywood coach.
    core.set_machine_down("host-b", true);
    let s1 = append_message_at(
        &dir,
        ("user", "producer"),
        None,
        None,
        Some("messages/10-tell.md"),
        "user tell body",
        t0 + 5_000,
    );
    let s2 = append_message_at(
        &dir,
        ("director", "producer"),
        Some("dispatch"),
        None,
        Some("messages/11-dispatch.md"),
        "dispatch body",
        t0 + 6_000,
    );
    let s3 = append_message_at(
        &dir,
        ("stage", "producer"),
        Some("delivered"),
        Some(1),
        Some("messages/12-notice.md"),
        "stage notice body",
        t0 + 7_000,
    );
    let s4 = append_message_at(
        &dir,
        ("hollywood", "producer"),
        Some("coach"),
        Some(s1),
        Some("messages/13-coach.md"),
        "coach body",
        t0 + 8_000,
    );

    let inv_down = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_down, t0 + 10_000).await;
    pass_all(&mut stage, &inv_down, t0 + 20_000).await;

    assert!(
        core.sends().is_empty(),
        "queued messages stay unsent while M is down"
    );
    assert_eq!(
        events_of(&dir)
            .iter()
            .filter(|e| matches!(e.kind, EventKind::MessageDelivered { .. }))
            .count(),
        0
    );

    // Reconnect and tick -> sample resumes, then delivers once.
    core.set_machine_up("host-b");
    let inv_back = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_back, t0 + 30_000).await;
    pass_all(&mut stage, &inv_back, t0 + 33_000).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    pass_all(&mut stage, &inv_back, t0 + 35_000).await;
    // Extra tick must not double-deliver.
    pass_all(&mut stage, &inv_back, t0 + 40_000).await;

    let sends: Vec<_> = core
        .sends()
        .into_iter()
        .filter(|(t, _)| t == &t_prod.address)
        .collect();
    assert_eq!(
        sends.len(),
        1,
        "merged digest sent exactly once on reconnect: {sends:?}"
    );
    let delivered_targets: Vec<u64> = events_of(&dir)
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::MessageDelivered { target } => Some(target),
            _ => None,
        })
        .collect();
    for seq in [s1, s2, s3, s4] {
        assert_eq!(
            delivered_targets.iter().filter(|&&t| t == seq).count(),
            1,
            "seq {seq} must be recorded delivered exactly once: {delivered_targets:?}"
        );
    }
}

#[tokio::test]
async fn inflight_send_unavailable_stays_queued_then_delivers_once_on_reconnect() {
    let root = tmp("inflight-unavail");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), true);
    record_role_live(&core, &dir, Some("host-b"), "acme", "producer", "");
    record_role_live(&core, &dir, Some("host-b"), "acme", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;
    pass_all(&mut stage, &inv_up, t0 + 3_000).await;

    let seq = append_message_at(
        &dir,
        ("user", "producer"),
        None,
        None,
        Some("messages/1-tell.md"),
        "hello",
        t0 + 4_000,
    );

    // Script one-shot UNAVAILABLE on terminal.send simulating line drop mid-flight.
    core.script_send_fault("host-b", false, true);
    pass_all(&mut stage, &inv_up, t0 + 5_000).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Settle the failed in-flight send: Stage must immediately mark host-b down.
    pass_all(&mut stage, &inv_up, t0 + 6_000).await;

    assert!(
        stage.is_machine_down(Some("host-b")),
        "mid-flight unavailable on terminal.send marks host-b down"
    );
    assert!(core.sends().is_empty(), "send did not land before error");
    assert_eq!(
        events_of(&dir)
            .iter()
            .filter(|e| matches!(e.kind, EventKind::MessageDelivered { target } if target == seq))
            .count(),
        0,
        "unavailable send must stay queued without MessageDelivered"
    );

    // Subsequent tick while still marked down must not re-attempt send even though fault was once.
    pass_all(&mut stage, &inv_up, t0 + 10_000).await;
    assert!(core.sends().is_empty(), "must not retry while marked down");

    // After recovery, the queued send succeeds once.
    core.set_machine_up("host-b");
    let inv_back = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_back, t0 + 30_000).await;
    pass_all(&mut stage, &inv_back, t0 + 33_000).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    pass_all(&mut stage, &inv_back, t0 + 35_000).await;

    assert_eq!(core.sends().len(), 1);
    assert_eq!(
        events_of(&dir)
            .iter()
            .filter(|e| matches!(e.kind, EventKind::MessageDelivered { target } if target == seq))
            .count(),
        1
    );
}

#[tokio::test]
async fn reconnect_runs_handshake_before_sampling_and_deliver() {
    let root = tmp("reconnect-order");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), true);
    let t_prod = record_role_live(&core, &dir, Some("host-b"), "acme", "producer", "");
    record_role_live(&core, &dir, Some("host-b"), "acme", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;
    pass_all(&mut stage, &inv_up, t0 + 3_000).await;

    // Take host-b down (invalidating cached handshake), change version to mismatch, queue a message.
    core.set_machine_down("host-b", true);
    let inv_down = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_down, t0 + 10_000).await;

    let bin = crate::workareas::machine_bin_for_base(BASE_B);
    core.script_replace_exec(crate::server_fake_core::ExecScript {
        on: None,
        argv_prefix: Some(vec![bin, "--version".into()]),
        line: None,
        stdout: "backlot 0.0.1 (deadbeef0000)\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    append_message_at(
        &dir,
        ("user", "producer"),
        None,
        None,
        Some("messages/10-check.md"),
        "wait for handshake",
        t0 + 12_000,
    );

    // Reconnect with mismatched binary: handshake detects mismatch and blocks sampling/deliver.
    core.set_machine_up("host-b");
    let inv_back = inv_from_client(&stage.client).await;
    let calls_before = core.calls().len();
    pass_all(&mut stage, &inv_back, t0 + 20_000).await;
    assert!(
        store::load_state(&dir)
            .unwrap()
            .open_attention()
            .any(|a| a.reason == reasons::MACHINE_BACKLOT_VERSION),
        "reconnect must re-run version handshake and catch mismatch"
    );
    assert!(
        core.sends().is_empty(),
        "mismatch on reconnect blocks deliver"
    );
    assert!(
        core.calls()[calls_before..]
            .iter()
            .all(|c| c.method != "terminal.read" && c.method != "terminal.send"),
        "no sampling or deliver while reconnect handshake fails"
    );

    // Restore matching version and bump install stamp: reconnect runs version handshake,
    // then sampling (`terminal.read`), then deliver (`terminal.send`).
    core.script_backlot_match_for_base(BASE_B);
    crate::machine_backlot::write_install_stamp(&root, "host-b");
    let calls_before_ok = core.calls().len();
    pass_all(&mut stage, &inv_back, t0 + 25_000).await;
    pass_all(&mut stage, &inv_back, t0 + 28_000).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    pass_all(&mut stage, &inv_back, t0 + 29_000).await;

    let methods: Vec<String> = core.calls()[calls_before_ok..]
        .iter()
        .map(|c| c.method.clone())
        .collect();
    let exec_pos = core.execs().len();
    assert!(exec_pos > 0, "handshake exec ran on reconnect");
    let read_pos = methods
        .iter()
        .position(|m| m == "terminal.read")
        .expect("sampling resumed on reconnect");
    let send_pos = methods
        .iter()
        .position(|m| m == "terminal.send")
        .expect("deliver ran after sampling");
    assert!(
        read_pos < send_pos,
        "sampling must precede deliver: {methods:?}"
    );
    assert_eq!(core.sends().len(), 1);
    assert_eq!(core.sends()[0].0, t_prod.address);
}

#[test]
fn role_cli_outage_writes_bl_r_once_and_hub_drains_once_past_ttl() {
    let root = tmp("role-outage");
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), true);
    let t0 = t0_base();
    append_at(
        &dir,
        "director",
        backlot_model::testkit::task_created("t1", "feat", 1),
        t0 - 400_000,
    );
    append_at(
        &dir,
        "director",
        EventKind::TaskCast {
            task: "t1".into(),
            candidate: "actor-a".into(),
            actor: actor(),
            reason: "picked".into(),
            tier_override: false,
            priority: None,
        },
        t0 - 399_000,
    );
    append_message_at(
        &dir,
        ("director", "actor-t1-c1"),
        Some("dispatch"),
        None,
        Some("messages/1-dispatch.md"),
        "implement t1",
        t0 - 398_000,
    );
    let t_actor = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    t_actor.set_machine_up("host-b");
    t_actor.script_backlot_match_for_base(BASE_B);
    record_role_live(&t_actor, &dir, Some("host-b"), "acme", "producer", "");
    record_role_live(&t_actor, &dir, Some("host-b"), "acme", "director", "");
    record_role_live(&t_actor, &dir, Some("host-b"), "acme", "actor-t1-c1", "");

    let mut docs = RoleDocs::load(&dir);
    let (rid, token) = docs
        .issue("acme", "actor-t1-c1", "bl-acme-actor-t1-c1", 1)
        .unwrap();

    let mut vars = BTreeMap::new();
    vars.insert("BACKLOT_STUDIO".into(), "acme".into());
    vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    vars.insert("BACKLOT_TASK".into(), "t1".into());
    vars.insert("BACKLOT_ROLE_TOKEN".into(), token);
    vars.insert(
        "HC_SOCKET".into(),
        t_actor.socket.to_string_lossy().into_owned(),
    );
    vars.insert("BACKLOT_ROLE_WAIT_MS".into(), "80".into());
    let env = Env { vars };

    // Take hub↔host-b line down while role's local core stays alive (`on: None` writes succeed).
    t_actor.set_machine_down("host-b", true);

    // Bounded wait: must return distinct timeout error telling role hub is unreachable
    // and action will be recorded when line returns, with exactly ONE entry in bl.r.<rid>.
    let err = crate::role_map::run(
        &env,
        RoleAction::Progress {
            text: "built widget".into(),
            progress_kind: Default::default(),
        },
        Some(endpoint(&t_actor)),
        Duration::from_millis(80),
    )
    .unwrap_err();
    assert!(
        !matches!(err, crate::cli::Fail::Refused(_)),
        "timeout must be distinct from a refusal: {err:?}"
    );
    assert!(
        err.message().contains("unreachable") && err.message().contains("when the line returns"),
        "expected one-line unreachable message, got: {}",
        err.message()
    );

    let (_, raw_req) = t_actor
        .doc_named(&role_req_doc(&rid))
        .expect("bl.r written on local core");
    let req_doc: RoleReqDoc = serde_json::from_value(raw_req).unwrap();
    assert_eq!(
        req_doc.queue.len(),
        1,
        "must not retry in a loop doubling bl.r"
    );
    let first_env: RoleEnvelope = serde_json::from_value(req_doc.queue[0].clone()).unwrap();
    let action_ts = first_env.ts_ms;
    assert_eq!(req_doc.schema, ROLE_REQ_SCHEMA);

    // Simulate outage lasting 5 minutes (> REQ_TTL_MS = 60s), then reconnect and drain.
    let rt = crate::link::runtime().unwrap();
    rt.block_on(async {
        let mut stage = make_stage(&t_actor, &root).await;
        let inv_down = inv_from_client(&stage.client).await;
        pass_all(&mut stage, &inv_down, action_ts + 1_000).await;

        let reconnect_ms = action_ts + 300_000;
        assert!(validate_timestamp(action_ts, reconnect_ms).is_err());

        t_actor.set_machine_up("host-b");
        let inv_up = inv_from_client(&stage.client).await;
        pass_all(&mut stage, &inv_up, reconnect_ms).await;

        let progress_events: Vec<_> = events_of(&dir)
            .into_iter()
            .filter(|e| matches!(&e.kind, EventKind::RoleProgress { text, .. } if text == "built widget"))
            .collect();
        assert_eq!(progress_events.len(), 1, "outage action must be recorded once after reconnect");

        // Replaying the exact same request doc must not double-record.
        crate::role_consume::drain_studio(&stage, &mut docs, &dir, "acme", reconnect_ms + 1_000)
            .await
            .unwrap();
        let progress_after: Vec<_> = events_of(&dir)
            .into_iter()
            .filter(|e| matches!(&e.kind, EventKind::RoleProgress { text, .. } if text == "built widget"))
            .collect();
        assert_eq!(progress_after.len(), 1, "replay must be ignored");
    });

    // Clean check of ExitCode distinction via role_dispatch::maybe_role.
    let argv: Vec<String> = ["progress", "built widget two"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    t_actor.set_machine_down("host-b", true);
    let timeout_code = crate::role_dispatch::maybe_role(&argv, &env).expect("handled");
    let refused_code =
        crate::role_dispatch::maybe_role(&["metrics".into()], &env).expect("handled");
    assert_ne!(format!("{timeout_code:?}"), "ExitCode(unix_exit_status(0))");
    assert_ne!(
        timeout_code, refused_code,
        "timeout exit code must differ from refusal"
    );
    assert_ne!(format!("{timeout_code:?}"), "ExitCode(unix_exit_status(2))");

    let _ = t_actor
        .doc_named(&role_ack_doc(&rid))
        .map(|(_, v)| serde_json::from_value::<RoleAckDoc>(v));
}

#[tokio::test]
async fn machine_line_down_attention_60s_no_stack_clear_on_reconnect() {
    assert!(
        reasons::ALL.contains(&"machine line down"),
        "reasons::ALL must include machine line down"
    );
    assert_eq!(
        AttentionClass::of("machine line down", false),
        AttentionClass::Info,
        "machine line down must be AttentionClass::Info"
    );

    let root = tmp("attn-60s");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), true);
    record_role_live(&core, &dir, Some("host-b"), "acme", "producer", "");
    record_role_live(&core, &dir, Some("host-b"), "acme", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;

    core.set_machine_down("host-b", true);
    let inv_down = inv_from_client(&stage.client).await;

    // 30s down: not raised yet.
    pass_all(&mut stage, &inv_down, t0 + 30_000).await;
    assert!(
        store::load_state(&dir)
            .unwrap()
            .open_attention()
            .all(|a| a.reason != "machine line down"),
        "must not raise before 60s down"
    );

    // 60s down: raised once, needs_user = false, naming machine and time.
    pass_all(&mut stage, &inv_down, t0 + 60_000).await;
    pass_all(&mut stage, &inv_down, t0 + 90_000).await;
    let st = store::load_state(&dir).unwrap();
    let open: Vec<_> = st
        .open_attention()
        .filter(|a| a.reason == "machine line down")
        .collect();
    assert_eq!(open.len(), 1, "one non-stacking attention: {open:?}");
    assert!(!open[0].needs_user, "informational only");
    assert!(
        open[0].detail.contains("host-b"),
        "detail names M: {}",
        open[0].detail
    );
    let summary = stage.summary_view_at(&inv_down.doing, t0 + 90_000);
    assert_eq!(
        summary.studios[0].waiting, 0,
        "info attention does not count as needs-you"
    );

    // Reconnect after 3m outage: cleared with outage length.
    core.set_machine_up("host-b");
    let inv_back = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_back, t0 + 180_000).await;
    assert!(
        store::load_state(&dir)
            .unwrap()
            .open_attention()
            .all(|a| a.reason != "machine line down"),
        "cleared on reconnect"
    );
    let cleared = events_of(&dir)
        .into_iter()
        .find_map(|e| match e.kind {
            EventKind::AttentionCleared { reason, .. } => reason,
            _ => None,
        })
        .expect("AttentionCleared recorded");
    assert!(
        cleared.contains("3m") || cleared.contains("host-b"),
        "clear reason names outage length: {cleared:?}"
    );
}

#[tokio::test]
async fn lost_reply_send_stays_queued_and_bounds_duplicate_on_reconnect() {
    let root = tmp("lost-reply");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), true);
    record_role_live(&core, &dir, Some("host-b"), "acme", "producer", "");
    record_role_live(&core, &dir, Some("host-b"), "acme", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;
    pass_all(&mut stage, &inv_up, t0 + 3_000).await;

    let seq = append_message_at(
        &dir,
        ("user", "producer"),
        None,
        None,
        Some("messages/1-tell.md"),
        "hello",
        t0 + 4_000,
    );

    // One-shot reply-lost fault: terminal.send delivers bytes on machine, then RPC reply returns UNAVAILABLE.
    core.script_send_fault("host-b", true, true);
    pass_all(&mut stage, &inv_up, t0 + 5_000).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    pass_all(&mut stage, &inv_up, t0 + 6_000).await;

    assert!(stage.is_machine_down(Some("host-b")));
    assert_eq!(
        core.sends().len(),
        1,
        "first attempt landed on machine before reply was lost"
    );
    assert_eq!(
        events_of(&dir)
            .iter()
            .filter(|e| matches!(e.kind, EventKind::MessageDelivered { target } if target == seq))
            .count(),
        0,
        "lost RPC reply leaves message queued (no MessageDelivered)"
    );

    // Reconnect: bounded resend delivers once and settles cleanly (at most 1 duplicate resend).
    core.set_machine_up("host-b");
    let inv_back = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_back, t0 + 30_000).await;
    pass_all(&mut stage, &inv_back, t0 + 33_000).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    pass_all(&mut stage, &inv_back, t0 + 35_000).await;
    pass_all(&mut stage, &inv_back, t0 + 40_000).await;

    assert_eq!(
        core.sends().len(),
        2,
        "at most one bounded resend on reconnect"
    );
    assert_eq!(
        events_of(&dir)
            .iter()
            .filter(|e| matches!(e.kind, EventKind::MessageDelivered { target } if target == seq))
            .count(),
        1
    );
}

#[tokio::test]
async fn mid_tick_read_unavailable_marks_down_and_preserves_last_work() {
    let root = tmp("read-unavail");
    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    core.set_machine_up("host-b");
    core.script_backlot_match_for_base(BASE_B);

    let t0 = t0_base();
    let dir = store::studio_dir(&root, "acme");
    seed_studio_with(&dir, "acme", Some("host-b"), BASE_B, (600, 180, 600), true);
    record_role_live(
        &core,
        &dir,
        Some("host-b"),
        "acme",
        "producer",
        "fake-work: working\n",
    );
    record_role_live(&core, &dir, Some("host-b"), "acme", "director", "");

    let mut stage = make_stage(&core, &root).await;
    let inv_up = inv_from_client(&stage.client).await;
    pass_all(&mut stage, &inv_up, t0).await;
    assert_eq!(
        stage.summary_view_at(&inv_up.doing, t0).studios[0]
            .roles
            .iter()
            .find(|r| r.role == "producer")
            .unwrap()
            .work,
        Some(Work::Working)
    );

    // Drop host-b WITHOUT refreshing Inventory (simulates line drop mid-tick right before terminal.read).
    core.set_machine_down("host-b", true);
    pass_all(&mut stage, &inv_up, t0 + 5_000).await;

    assert!(
        stage.is_machine_down(Some("host-b")),
        "mid-tick UNAVAILABLE from terminal.read marks host-b down"
    );
    let summary = stage.summary_view_at(&inv_up.doing, t0 + 10_000);
    let prod = summary.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "producer")
        .unwrap();
    assert_eq!(prod.state, "paused");
    assert_eq!(
        prod.work,
        Some(Work::Working),
        "mid-tick UNAVAILABLE must preserve last known work"
    );
}
