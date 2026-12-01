//! End-to-end CLI, stage card proposal/apply/cancel/suppression,
//! `ask --remote`, `permit list|revoke`, candidate inheritance, native writer
//! exclusion, and `plugin.backlot.req` tests for `RemoteAccess`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use backlot_model::event::{EventKind, PermitKind, PermitScope, RefusalDisposition};
use backlot_model::hollywood::{CardAction, CardBase, CardState};
use backlot_model::req_results::{CardApplyResult, CardCancelResult, CardShowResult};
use backlot_model::req_wire::{
    REQ_DOC_NAME, REQ_SCHEMA, RES_DOC_NAME, ReqAction, ReqEnvelope, ResDoc,
};
use backlot_model::role_wire::RoleAction;
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, fixture, ok, scratch};
use crate::daemon::Stage;
use crate::doc_req::Consumer;
use crate::doc_req_fake_core::FakeCore;
use crate::guard::{apply_env, prepare_role, run_in_with_stdin};
use crate::store;

async fn dummy_stage(base: &Path) -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let req: Value = serde_json::from_slice(&hello).unwrap();
        let reply = serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": req["id"],
            "result": {
                "generation": 1, "version": "fake-core 0.0",
                "framed": true,
                "core": {"id": "core-1", "name": "fake"},
                "methods": [], "features": [],
            }
        }))
        .unwrap();
        write.write_all(&reply).await.unwrap();
        write.write_all(b"\n").await.unwrap();
        while let Ok(Some(_)) = reader.read_frame().await {}
    });
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage.path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    stage
}

fn setup_remote_studio() -> (crate::cli_testkit::Scratch, Env, PathBuf, PathBuf, PathBuf) {
    let (scratch, mut env) = scratch();
    let repo = scratch.files.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let cast = fixture(
        &scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{CAST_TOML}"),
    );
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo {} --init --cast {cast}",
            repo.display()
        ),
    );
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let req = fixture(&scratch, "req.md", "# req\n");
    let mut prod_env = Env {
        vars: env.vars.clone(),
    };
    prod_env
        .vars
        .insert("BACKLOT_ROLE".into(), "producer".into());
    ok(&prod_env, &format!("req revise --file {req} --summary s"));
    let acc = fixture(&scratch, "acc.md", "# acc\n");
    let work = sdir.join("work/t1");
    fs::create_dir_all(&work).unwrap();
    env.vars.insert("BACKLOT_ROLE".into(), "director".into());
    ok(
        &env,
        &format!("task new --title Probe --kind feature --acceptance-file {acc}"),
    );
    ok(&env, "cast --task t1 --actor actor-a --reason fit");

    let exe_dir = scratch.files.join("exe");
    let real_bin = scratch.files.join("real-bin");
    let role_dir = sdir.join("roles/actor-t1-c1");
    fs::create_dir_all(&exe_dir).unwrap();
    fs::create_dir_all(&real_bin).unwrap();
    let mock_backlot = exe_dir.join("backlot");
    fs::write(&mock_backlot, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&mock_backlot, fs::Permissions::from_mode(0o755)).unwrap();
    let fake_ssh = real_bin.join("ssh");
    fs::write(&fake_ssh, "#!/bin/sh\necho \"real-ssh:$*\"\n").unwrap();
    fs::set_permissions(&fake_ssh, fs::Permissions::from_mode(0o755)).unwrap();
    prepare_role(&role_dir, exe_dir.to_str().unwrap()).unwrap();

    env.vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    env.vars.insert("BACKLOT_TASK".into(), "t1".into());
    apply_env(
        &mut env.vars,
        &role_dir,
        exe_dir.to_str().unwrap(),
        real_bin.to_str().unwrap(),
        None,
    );
    (scratch, env, exe_dir, work, sdir)
}

fn user_env_for(state_dir: &Path) -> Env {
    Env {
        vars: [(
            "BACKLOT_STATE_DIR".to_string(),
            state_dir.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    }
}

#[test]
fn end_to_end_remote_card_apply_inherit_cancel_suppress_ask_and_revoke() {
    let (scratch, actor_env, exe_dir, work, sdir) = setup_remote_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let user_env = user_env_for(&scratch.dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(dummy_stage(&scratch.dir));

    // 1. First `ssh host-a uptime` refuses -> RoleRefused with hosts & NO outward action attention.
    let argv: Vec<String> = ["ssh", "--", "host-a", "uptime"]
        .into_iter()
        .map(String::from)
        .collect();
    let (c1, msg1) = run_in_with_stdin(&argv, &actor_env, &work, false, "");
    assert_eq!(c1, ExitCode::from(126));
    let m1 = msg1.unwrap();
    assert!(m1.contains("actor-a") && m1.contains("host-a"), "{m1}");
    assert!(!m1.contains("ask --run"), "{m1}");

    let (events, _) = store::load_events(&sdir).unwrap();
    assert!(!events.iter().any(|e| matches!(
        &e.kind,
        EventKind::AttentionRaised { reason, .. } if reason == backlot_model::event::OUTWARD_ACTION
    )));

    // 2. Propose yields one RemoteAccess card; second refusal keeps exactly one card.
    stage.propose_outward(&hdir).unwrap();
    let argv2: Vec<String> = ["ssh", "--", "host-a", "ls"]
        .into_iter()
        .map(String::from)
        .collect();
    let (c2, _) = run_in_with_stdin(&argv2, &actor_env, &work, false, "");
    assert_eq!(c2, ExitCode::from(126));
    stage.propose_outward(&hdir).unwrap();

    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards.len(), 1);
    let card1 = &hstate.cards[&1];
    assert_eq!(
        card1.action.label(),
        "allow actor-a in acme-shop to connect to host-a \u{2014} ssh host-a uptime"
    );
    assert_eq!(card1.base, CardBase::MissingRemoteGrants);

    // 3. Card surfaces: CLI `card list` / `card show`, Hollywood `card show`, and `plugin.backlot.req`.
    let listed = ok(&user_env, "card list");
    assert!(
        listed.contains("allow actor-a in acme-shop to connect to host-a"),
        "{listed}"
    );
    let shown = ok(&user_env, "card show c1");
    assert!(
        shown.contains("role: actor-a") && shown.contains("hosts: host-a"),
        "{shown}"
    );
    let hw_env = Env {
        vars: [
            (
                "BACKLOT_STATE_DIR".to_string(),
                scratch.dir.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_ROLE".to_string(), "hollywood".to_string()),
        ]
        .into_iter()
        .collect(),
    };
    let hw_shown = ok(&hw_env, "card show c1");
    assert!(hw_shown.contains("hosts: host-a"), "{hw_shown}");

    // 4. Apply card -> PermitGranted (kind remote, scope role, candidate key, outward=true) + notice.
    ok(&user_env, "card apply c1");
    stage.hcards(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards[&1].state, CardState::Done);

    let sstate = store::load_state(&sdir).unwrap();
    let remote_grants: Vec<_> = sstate
        .permits
        .values()
        .filter(|p| p.kind == PermitKind::Remote)
        .collect();
    assert_eq!(remote_grants.len(), 1);
    let pid = remote_grants[0].id.clone();
    assert_eq!(remote_grants[0].scope, PermitScope::Role);
    assert_eq!(remote_grants[0].role.as_deref(), Some("actor-a"));
    assert_eq!(remote_grants[0].rule, "host-a");
    assert!(remote_grants[0].outward);

    // Native runner writer must ignore PermitKind::Remote.
    let mut launch = crate::runners::Launch {
        argv: Vec::new(),
        env: Default::default(),
        session: crate::runners::Session::PostLaunch,
        hooks: None,
        prep: None,
    };
    crate::runners::apply_permits(&mut launch, "claude", &[remote_grants[0].clone()]);
    assert!(
        launch.argv.is_empty(),
        "Remote permit must not emit runner flags"
    );

    // `permit list` shows it.
    let plist = ok(&user_env, "permit list --studio acme-shop --as user");
    assert!(
        plist.contains("remote") && plist.contains("host-a"),
        "{plist}"
    );

    // Stage approved notice queued to requesting role.
    let notices = crate::notices::owed(&sstate, &sdir);
    assert!(
        notices.iter().any(|n| {
            n.to == "actor-t1-c1"
                && n.body.contains(
                    "connections to host-a are approved for actor-a; run your command again",
                )
        }),
        "{notices:?}"
    );

    // 5. Same command now Allowed!
    let (c_ok, out_ok) = run_in_with_stdin(&argv, &actor_env, &work, false, "");
    assert_eq!(c_ok, ExitCode::SUCCESS, "{out_ok:?}");

    // 6. Another actor of the SAME candidate (`actor-a`) on task `t2` inherits the grant -> Allowed!
    let dir_env = Env {
        vars: [
            (
                "BACKLOT_STATE_DIR".to_string(),
                scratch.dir.to_string_lossy().into_owned(),
            ),
            ("BACKLOT_STUDIO".to_string(), "acme-shop".to_string()),
            ("BACKLOT_ROLE".to_string(), "director".to_string()),
        ]
        .into_iter()
        .collect(),
    };
    let acc2 = fixture(&scratch, "acc2.md", "# acc2\n");
    ok(
        &dir_env,
        &format!("task new --title Probe2 --kind feature --acceptance-file {acc2}"),
    );
    ok(&dir_env, "cast --task t2 --actor actor-a --reason reuse");
    let work2 = sdir.join("work/t2");
    fs::create_dir_all(&work2).unwrap();
    let role_dir2 = sdir.join("roles/actor-t2-c1");
    prepare_role(&role_dir2, exe_dir.to_str().unwrap()).unwrap();
    let mut t2_env = Env {
        vars: actor_env.vars.clone(),
    };
    t2_env
        .vars
        .insert("BACKLOT_ROLE".into(), "actor-t2-c1".into());
    t2_env.vars.insert("BACKLOT_TASK".into(), "t2".into());
    let real_bin = scratch.files.join("real-bin");
    apply_env(
        &mut t2_env.vars,
        &role_dir2,
        exe_dir.to_str().unwrap(),
        real_bin.to_str().unwrap(),
        None,
    );
    let (c_t2, out_t2) = run_in_with_stdin(&argv, &t2_env, &work2, false, "");
    assert_eq!(c_t2, ExitCode::SUCCESS, "{out_t2:?}");

    // 7. A different role (`writer`) still gets a NEW card.
    let role_dir_w = sdir.join("roles/writer");
    prepare_role(&role_dir_w, exe_dir.to_str().unwrap()).unwrap();
    let mut w_env = Env {
        vars: actor_env.vars.clone(),
    };
    w_env.vars.insert("BACKLOT_ROLE".into(), "writer".into());
    w_env.vars.remove("BACKLOT_TASK");
    apply_env(
        &mut w_env.vars,
        &role_dir_w,
        exe_dir.to_str().unwrap(),
        real_bin.to_str().unwrap(),
        None,
    );
    let (c_w, _) = run_in_with_stdin(&argv, &w_env, &work, false, "");
    assert_eq!(c_w, ExitCode::from(126));
    stage.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards.len(), 2);
    let c2_id = *hstate.cards.keys().max().unwrap();
    assert!(
        matches!(&hstate.cards[&c2_id].action, CardAction::RemoteAccess { role, .. } if role == "writer")
    );

    // 8. Cancel c2 -> decline notice, AND later refusal in same session repeats decline without new card.
    ok(
        &user_env,
        &format!("card cancel c{c2_id} --reason no-writer-ssh"),
    );
    stage.hcards(&hdir).unwrap();
    let sstate = store::load_state(&sdir).unwrap();
    let dec_notices = crate::notices::owed(&sstate, &sdir);
    assert!(dec_notices.iter().any(|n| {
        n.to == "writer"
            && n.body.contains("the person declined connections to host-a; don't retry; tell the producer why it is needed")
    }), "{dec_notices:?}");
    let (c_w2, msg_w2) = run_in_with_stdin(&argv, &w_env, &work, false, "");
    assert_eq!(c_w2, ExitCode::from(126));
    assert!(
        msg_w2
            .unwrap()
            .contains("the person declined connections to host-a")
    );
    stage.propose_outward(&hdir).unwrap();
    assert_eq!(store::load_hstate(&hdir).unwrap().cards.len(), 2);

    // 9. Explicit `backlot ask --remote` re-asks after cancel and carries `--why`.
    let mut w_cli_env = Env {
        vars: user_env.vars.clone(),
    };
    w_cli_env
        .vars
        .insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    w_cli_env
        .vars
        .insert("BACKLOT_ROLE".into(), "writer".into());
    ok(&w_cli_env, "ask --remote host-a --why need_server_logs");
    // Duplicate ask while open keeps same single card.
    stage.propose_outward(&hdir).unwrap();
    ok(&w_cli_env, "ask --remote host-a --why again");
    stage.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards.len(), 3);
    let c3_id = *hstate.cards.keys().max().unwrap();
    assert_eq!(hstate.cards[&c3_id].why, "need_server_logs");

    // 10. `permit revoke` removes actor-a's grant -> next `ssh host-a uptime` refuses again & raises new card c4.
    ok(
        &user_env,
        &format!("permit revoke --studio acme-shop --as user --id {pid}"),
    );
    let (c_rev, _) = run_in_with_stdin(&argv, &actor_env, &work, false, "");
    assert_eq!(c_rev, ExitCode::from(126));
    stage.propose_outward(&hdir).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards.len(), 4);
}

#[test]
fn plugin_req_shows_applies_and_cancels_remote_access_cards() {
    let (scratch, actor_env, _exe_dir, work, _sdir) = setup_remote_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = rt.block_on(FakeCore::spawn(scratch.dir.join("hc.sock")));
    let mut stage = Stage::for_test(rt.block_on(core.client()));
    stage.base = scratch.dir.to_path_buf();
    stage.env_vars = user_env_for(&scratch.dir).vars;

    // Actor hits ssh -> CardAction::RemoteAccess c1 proposed.
    let argv: Vec<String> = ["ssh", "--", "host-a", "uptime"]
        .into_iter()
        .map(String::from)
        .collect();
    let (code, _) = run_in_with_stdin(&argv, &actor_env, &work, false, "");
    assert_eq!(code, ExitCode::from(126));
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();

    // Writer asks for host-b -> c2 proposed.
    let mut w_env = user_env_for(&scratch.dir);
    w_env
        .vars
        .insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    w_env.vars.insert("BACKLOT_ROLE".into(), "writer".into());
    ok(&w_env, "ask --remote host-b --why check_host_b");
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();

    let mut consumer = Consumer::load(&stage.base, crate::live::now_ms());
    let now_ms = crate::live::now_ms();
    let show_req =
        ReqEnvelope::new("req-show-1", now_ms, &ReqAction::CardShow { id: 1 }, None).unwrap();
    let apply_req =
        ReqEnvelope::new("req-apply-1", now_ms, &ReqAction::CardApply { id: 1 }, None).unwrap();
    let cancel_req = ReqEnvelope::new(
        "req-cancel-2",
        now_ms,
        &ReqAction::CardCancel {
            id: 2,
            reason: "nope".into(),
        },
        None,
    )
    .unwrap();
    core.set_raw_doc(
        REQ_DOC_NAME,
        json!({ "schema": REQ_SCHEMA, "queue": [show_req, apply_req, cancel_req] }),
    );
    assert!(rt.block_on(consumer.process(&stage, now_ms)).unwrap());

    let (_, res_val) = core.doc(RES_DOC_NAME).unwrap();
    let res_doc: ResDoc = serde_json::from_value(res_val).unwrap();
    let show_res: CardShowResult = serde_json::from_value(
        res_doc
            .acks
            .iter()
            .find(|a| a.req_id == "req-show-1")
            .unwrap()
            .result
            .clone()
            .unwrap(),
    )
    .unwrap();
    assert!(matches!(show_res.action, CardAction::RemoteAccess { .. }));
    let apply_res: CardApplyResult = serde_json::from_value(
        res_doc
            .acks
            .iter()
            .find(|a| a.req_id == "req-apply-1")
            .unwrap()
            .result
            .clone()
            .unwrap(),
    )
    .unwrap();
    assert!(apply_res.stale.is_none());
    let cancel_res: CardCancelResult = serde_json::from_value(
        res_doc
            .acks
            .iter()
            .find(|a| a.req_id == "req-cancel-2")
            .unwrap()
            .result
            .clone()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cancel_res.reason, "nope");

    // Reconcile applied/cancelled cards -> c1 Done (grant recorded), c2 Denied completion recorded.
    rt.block_on(stage.hcards_async(&hdir)).unwrap();
    let hstate = store::load_hstate(&hdir).unwrap();
    assert_eq!(hstate.cards[&1].state, CardState::Done);
    assert_eq!(hstate.cards[&2].state, CardState::Cancelled);

    // RoleAction::AskRemote round-trips cleanly.
    let action = crate::role_map::to_action(
        &crate::args::Cmd::AskRemote {
            hosts: vec!["host-c".into()],
            why: Some("deploy".into()),
        },
        None,
    )
    .unwrap();
    assert!(matches!(action, RoleAction::AskRemote { hosts, .. } if hosts == vec!["host-c"]));
}

#[test]
fn sshpass_password_never_leaks_to_ledgers_card_show_or_plugin() {
    let (scratch, actor_env, _exe_dir, work, sdir) = setup_remote_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let user_env = user_env_for(&scratch.dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = rt.block_on(FakeCore::spawn(scratch.dir.join("hc.sock")));
    let mut stage = Stage::for_test(rt.block_on(core.client()));
    stage.base = scratch.dir.to_path_buf();
    stage.env_vars = user_env.vars.clone();

    let argv: Vec<String> = ["sshpass", "-p", "S3cret", "ssh", "host-a", "uptime"]
        .into_iter()
        .map(String::from)
        .collect();
    crate::guard::record_verdict_with_hosts(
        &actor_env,
        &work,
        "sshpass -p S3cret ssh host-a uptime",
        &argv,
        Some("remote connection"),
        RefusalDisposition::Card,
        &["host-a".into()],
    )
    .unwrap();
    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();

    let mut consumer = Consumer::load(&stage.base, crate::live::now_ms());
    let now_ms = crate::live::now_ms();
    let show_req = ReqEnvelope::new(
        "req-show-secret",
        now_ms,
        &ReqAction::CardShow { id: 1 },
        None,
    )
    .unwrap();
    core.set_raw_doc(
        REQ_DOC_NAME,
        json!({ "schema": REQ_SCHEMA, "queue": [show_req] }),
    );
    assert!(rt.block_on(consumer.process(&stage, now_ms)).unwrap());
    let (_, res_val) = core.doc(RES_DOC_NAME).unwrap();

    let studio_log = fs::read_to_string(sdir.join("events.jsonl")).unwrap();
    let hollywood_log = fs::read_to_string(hdir.join("events.jsonl")).unwrap();
    let card_shown = ok(&user_env, "card show c1");
    let hstate = store::load_hstate(&hdir).unwrap();
    let label = hstate.cards[&1].action.label();
    let res_text = res_val.to_string();

    for surface in [
        studio_log.as_str(),
        hollywood_log.as_str(),
        card_shown.as_str(),
        label.as_str(),
        res_text.as_str(),
    ] {
        assert!(!surface.contains("S3cret"), "secret leaked: {surface}");
    }
    assert!(
        card_shown.contains("sshpass -p *** ssh host-a uptime"),
        "{card_shown}"
    );
    assert!(
        label.contains("allow actor-a in acme-shop to connect to host-a"),
        "{label}"
    );
}

#[test]
fn pre_tool_hook_masks_env_and_url_credentials_everywhere() {
    let (scratch, actor_env, _exe_dir, work, sdir) = setup_remote_studio();
    let hdir = store::hollywood_dir(&scratch.dir);
    let user_env = user_env_for(&scratch.dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = rt.block_on(FakeCore::spawn(scratch.dir.join("hc.sock")));
    let mut stage = Stage::for_test(rt.block_on(core.client()));
    stage.base = scratch.dir.to_path_buf();
    stage.env_vars = user_env.vars.clone();

    let sig_file = scratch.files.join("signals.jsonl");
    let hook_args = vec![
        "--file".into(),
        sig_file.to_string_lossy().into_owned(),
        "--runner".into(),
        "claude".into(),
    ];
    for (ev, cmd) in [
        ("PreToolUse", "SSHPASS=S3cret sshpass -e ssh host-a uptime"),
        (
            "PreToolUse",
            "SSHPASS=S3cret sshpass -e ssh ssh://alice:S3cret@host-b --token Tok3n uptime",
        ),
        (
            "PermissionRequest",
            "SSHPASS=S3cret sshpass -e ssh host-a uptime",
        ),
    ] {
        let payload = json!({
            "hook_event_name": ev,
            "tool_name": "Bash",
            "tool_input": { "command": cmd },
            "cwd": work,
        })
        .to_string();
        let mut inp = payload.as_bytes();
        let mut out = Vec::new();
        assert_eq!(
            crate::hook::run_io_env(
                &hook_args,
                &actor_env,
                &work,
                std::time::Duration::from_secs(2),
                &mut inp,
                &mut out,
            ),
            ExitCode::SUCCESS
        );
        let out_str = String::from_utf8_lossy(&out);
        assert!(
            !out_str.contains("S3cret") && !out_str.contains("Tok3n"),
            "{out_str}"
        );
    }

    // Exercise `agy` PreToolUse payload with `SSHPASS=S3cret sshpass -e ssh host-c uptime` as well.
    let agy_payload = json!({
        "hookEventName": "PreToolUse",
        "toolCall": {
            "name": "run_command",
            "args": {
                "CommandLine": "SSHPASS=S3cret sshpass -e ssh host-c uptime",
                "Cwd": work,
            }
        },
        "cwd": work,
    })
    .to_string();
    let agy_args = vec![
        "--file".into(),
        sig_file.to_string_lossy().into_owned(),
        "--runner".into(),
        "agy".into(),
    ];
    let mut agy_in = agy_payload.as_bytes();
    let mut agy_out = Vec::new();
    assert_eq!(
        crate::hook::run_io_env(
            &agy_args,
            &actor_env,
            &work,
            std::time::Duration::from_secs(2),
            &mut agy_in,
            &mut agy_out,
        ),
        ExitCode::SUCCESS
    );
    let agy_str = String::from_utf8_lossy(&agy_out);
    assert!(
        agy_str.contains("host-c") && !agy_str.contains("S3cret"),
        "{agy_str}"
    );

    rt.block_on(stage.propose_outward_async(&hdir)).unwrap();
    let mut consumer = Consumer::load(&stage.base, crate::live::now_ms());
    let now_ms = crate::live::now_ms();
    let hstate = store::load_hstate(&hdir).unwrap();
    let reqs: Vec<_> = hstate
        .cards
        .keys()
        .enumerate()
        .map(|(i, id)| {
            ReqEnvelope::new(
                &format!("req-show-{i}"),
                now_ms,
                &ReqAction::CardShow { id: *id },
                None,
            )
            .unwrap()
        })
        .collect();
    assert!(!reqs.is_empty());
    core.set_raw_doc(REQ_DOC_NAME, json!({ "schema": REQ_SCHEMA, "queue": reqs }));
    assert!(rt.block_on(consumer.process(&stage, now_ms)).unwrap());
    let (_, res_val) = core.doc(RES_DOC_NAME).unwrap();

    let studio_log = fs::read_to_string(sdir.join("events.jsonl")).unwrap();
    let hollywood_log = fs::read_to_string(hdir.join("events.jsonl")).unwrap();
    let signals_log = fs::read_to_string(&sig_file).unwrap();
    let res_text = res_val.to_string();
    let shown_all: String = hstate
        .cards
        .keys()
        .map(|id| ok(&user_env, &format!("card show c{id}")))
        .collect::<Vec<_>>()
        .join("\n");

    for surface in [
        studio_log.as_str(),
        hollywood_log.as_str(),
        signals_log.as_str(),
        res_text.as_str(),
        shown_all.as_str(),
    ] {
        assert!(
            !surface.contains("S3cret") && !surface.contains("Tok3n"),
            "secret leaked: {surface}"
        );
    }
}
