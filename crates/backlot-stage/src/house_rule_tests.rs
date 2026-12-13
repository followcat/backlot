//! Tests for house-rules store, `CardAction::HouseRule`, commands,
//! prompt rendering + hash stability, and live idle-gated delivery.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use backlot_model::EventBy;
use backlot_model::event::{ActorIdentity, EventKind, StudioKind};
use backlot_model::hollywood::{
    CardAction, CardState, HOLLYWOOD_TERMINAL, HollywoodKind, RoleMotion,
};
use backlot_model::house_rules::{HouseRuleOp, MAX_ENABLED_RULES, MAX_RULE_CHARS};
use backlot_model::summary::Work;
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::cli::{Env, Fail};
use crate::cli_testkit::{CAST_TOML, fixture, scratch};
use crate::daemon::Stage;
use crate::deliver::Screen;
use crate::house_rule;
use crate::hstage::hkey;
use crate::prompts;
use crate::reconcile::{LiveTerminal, RoleKind, Start};
use crate::store;

fn run_args(env: &Env, args: &[&str]) -> Result<String, Fail> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    crate::cli_testkit::run_no_role_ancestor(&owned, env)
}

fn ok_args(env: &Env, args: &[&str]) -> String {
    run_args(env, args).unwrap_or_else(|e| panic!("expected Ok for {args:?}, got {e:?}"))
}

fn refused_args(env: &Env, args: &[&str]) -> String {
    match run_args(env, args) {
        Ok(out) => panic!("expected refusal for {args:?}, got Ok({out})"),
        Err(e) => e.message().to_string(),
    }
}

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
    stage
}

fn run_hcards(base: &Path, hdir: &Path) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let stage = dummy_stage(base).await;
        stage.hcards(hdir).unwrap();
    });
}

#[test]
fn store_write_read_revision_bumps_and_permissions() {
    let (s1, _env) = scratch();
    let base = s1.dir.to_path_buf();

    let add = CardAction::HouseRule {
        id: "prefer-rg".into(),
        op: HouseRuleOp::Add,
        roles: vec!["director".into(), "actor".into()],
        kinds: Some(vec![StudioKind::Fix]),
        text: "Always prefer rg over grep.".into(),
        why: "faster searches".into(),
    };
    assert!(house_rule::apply_card(&base, 1, &add, 1000).unwrap());

    let dir_mode = fs::metadata(house_rule::rules_dir(&base))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);

    let rule_path = house_rule::rules_dir(&base).join("prefer-rg.json");
    let file_mode = fs::metadata(&rule_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(file_mode, 0o600);

    let meta_mode = fs::metadata(house_rule::rules_dir(&base).join(".meta.json"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(meta_mode, 0o600);

    let stored = house_rule::load_rule(&base, "prefer-rg").unwrap().unwrap();
    assert_eq!(stored.revision, 1);
    assert_eq!(stored.approved_at_ms, 1000);
    assert!(stored.enabled);
    assert_eq!(house_rule::load_meta(&base).unwrap().revision, 1);

    // Idempotent replay of the same card_seq does not bump revision.
    assert!(!house_rule::apply_card(&base, 1, &add, 1000).unwrap());
    assert_eq!(house_rule::load_meta(&base).unwrap().revision, 1);

    let upd = CardAction::HouseRule {
        id: "prefer-rg".into(),
        op: HouseRuleOp::Update,
        roles: vec!["director".into()],
        kinds: None,
        text: "Use rg everywhere.".into(),
        why: "broader scope".into(),
    };
    assert!(house_rule::apply_card(&base, 2, &upd, 2000).unwrap());
    let updated = house_rule::load_rule(&base, "prefer-rg").unwrap().unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.text, "Use rg everywhere.");
    assert_eq!(house_rule::load_meta(&base).unwrap().revision, 2);

    let disabled = house_rule::disable_rule(&base, "prefer-rg").unwrap();
    assert!(!disabled.enabled);
    assert_eq!(house_rule::load_meta(&base).unwrap().revision, 3);

    let enabled = house_rule::enable_rule(&base, "prefer-rg", 3000).unwrap();
    assert!(enabled.enabled);
    assert_eq!(house_rule::load_meta(&base).unwrap().revision, 4);

    let retired = CardAction::HouseRule {
        id: "prefer-rg".into(),
        op: HouseRuleOp::Retire,
        roles: vec!["director".into()],
        kinds: None,
        text: "Use rg everywhere.".into(),
        why: "in shipped prompt".into(),
    };
    assert!(house_rule::apply_card(&base, 3, &retired, 4000).unwrap());
    assert!(house_rule::load_rule(&base, "prefer-rg").unwrap().is_none());
    assert_eq!(house_rule::load_meta(&base).unwrap().revision, 5);

    // list_rules + remove_rule work directly on stored rules.
    assert!(house_rule::apply_card(&base, 4, &add, 5000).unwrap());
    assert_eq!(house_rule::list_rules(&base).unwrap().len(), 1);
    house_rule::remove_rule(&base, "prefer-rg").unwrap();
    assert!(house_rule::list_rules(&base).unwrap().is_empty());
    assert_eq!(house_rule::load_meta(&base).unwrap().revision, 7);
}

#[test]
fn store_caps_and_unsafe_text_refuse_without_truncation() {
    let (s1, _env) = scratch();
    let base = s1.dir.to_path_buf();

    // Unsafe texts refuse via dry_run_action and apply_card.
    for bad in [
        "secret https://alice:tok@host-a.example/repo",
        "ghp_abcdefghijklmnopqrstuvwxyz1234",
        "<!-- comment marker -->",
        "# markdown heading\nrule",
        &"z".repeat(MAX_RULE_CHARS + 1),
    ] {
        let action = CardAction::HouseRule {
            id: "bad-rule".into(),
            op: HouseRuleOp::Add,
            roles: vec!["producer".into()],
            kinds: None,
            text: bad.into(),
            why: "test".into(),
        };
        assert!(
            house_rule::dry_run_action(&base, &action).is_err(),
            "expected dry_run refusal for: {bad:?}"
        );
    }

    // Add MAX_ENABLED_RULES small rules; 21st refuses.
    for i in 0..MAX_ENABLED_RULES {
        let a = CardAction::HouseRule {
            id: format!("r-{i:02}"),
            op: HouseRuleOp::Add,
            roles: vec!["writer".into()],
            kinds: None,
            text: "Keep brief crisp.".into(),
            why: "clarity".into(),
        };
        assert!(house_rule::apply_card(&base, i as u64 + 1, &a, 100).unwrap());
    }
    let extra = CardAction::HouseRule {
        id: "r-overflow".into(),
        op: HouseRuleOp::Add,
        roles: vec!["writer".into()],
        kinds: None,
        text: "One too many.".into(),
        why: "cap".into(),
    };
    assert!(house_rule::dry_run_action(&base, &extra).is_err());
    assert!(house_rule::apply_card(&base, 99, &extra, 200).is_err());

    // Prompt byte cap (~4 KB) per role refuses before count cap.
    let (s2, _env2) = scratch();
    let base2 = s2.dir.to_path_buf();
    let long_rule = "w".repeat(550);
    for i in 0..7 {
        let a = CardAction::HouseRule {
            id: format!("long-{i}"),
            op: HouseRuleOp::Add,
            roles: vec!["actor".into()],
            kinds: None,
            text: long_rule.clone(),
            why: "cap".into(),
        };
        house_rule::apply_card(&base2, i + 1, &a, 100).unwrap();
    }
    let overflows_bytes = CardAction::HouseRule {
        id: "long-overflow".into(),
        op: HouseRuleOp::Add,
        roles: vec!["actor".into()],
        kinds: None,
        text: long_rule,
        why: "cap".into(),
    };
    assert!(house_rule::dry_run_action(&base2, &overflows_bytes).is_err());
}

#[test]
fn card_propose_apply_add_update_retire_stale_and_role_gates() {
    let (s1, env) = scratch();
    let base = s1.dir.to_path_buf();
    let hdir = store::hollywood_dir(&base);

    // Non-Hollywood proposer is refused.
    let err = refused_args(
        &env,
        &[
            "hollywood",
            "propose",
            "house-rule",
            "--id",
            "no-mocks",
            "--roles",
            "actor",
            "--text",
            "Never use mock fixtures.",
            "--why",
            "person corrected",
            "--as",
            "director",
        ],
    );
    assert!(err.contains("hollywood"), "{err}");

    // Propose add by hollywood.
    let out = ok_args(
        &env,
        &[
            "hollywood",
            "propose",
            "house-rule",
            "--id",
            "no-mocks",
            "--roles",
            "actor,director",
            "--kinds",
            "fix",
            "--text",
            "Never mock database queries.",
            "--why",
            "person said always test real db",
            "--as",
            "hollywood",
        ],
    );
    assert!(out.contains("c1"), "{out}");

    // CardProposed in Hollywood's ledger holds full scope, text, why.
    let hs = store::load_hstate(&hdir).unwrap();
    match &hs.cards[&1].action {
        CardAction::HouseRule {
            id,
            op,
            roles,
            kinds,
            text,
            why,
        } => {
            assert_eq!(id, "no-mocks");
            assert_eq!(*op, HouseRuleOp::Add);
            assert_eq!(roles, &vec!["actor".to_string(), "director".to_string()]);
            assert_eq!(kinds.as_ref().unwrap(), &vec![StudioKind::Fix]);
            assert_eq!(text, "Never mock database queries.");
            assert_eq!(why, "person said always test real db");
        }
        other => panic!("unexpected card action: {other:?}"),
    }

    // Apply by non-user is refused.
    let err = refused_args(&env, &["card", "apply", "c1", "--as", "hollywood"]);
    assert!(err.contains("user"), "{err}");

    // Person applies c1 -> stage executes -> rule written at rev 1.
    ok_args(&env, &["card", "apply", "c1", "--as", "user"]);
    run_hcards(&base, &hdir);
    let r = house_rule::load_rule(&base, "no-mocks").unwrap().unwrap();
    assert_eq!(r.revision, 1);

    // Propose TWO updates for the SAME id; the second supersedes the first cleanly.
    ok_args(
        &env,
        &[
            "hollywood",
            "propose",
            "house-rule",
            "--id",
            "no-mocks",
            "--roles",
            "actor",
            "--text",
            "Superseded text.",
            "--why",
            "draft 1",
            "--as",
            "hollywood",
        ],
    );
    ok_args(
        &env,
        &[
            "hollywood",
            "propose",
            "house-rule",
            "--id",
            "no-mocks",
            "--roles",
            "actor,writer",
            "--text",
            "Never mock database queries or HTTP calls.",
            "--why",
            "updated scope",
            "--as",
            "hollywood",
        ],
    );

    // Also propose another card for a DIFFERENT id at the same time (batch-safe).
    ok_args(
        &env,
        &[
            "hollywood",
            "propose",
            "house-rule",
            "--id",
            "cite-files",
            "--roles",
            "writer",
            "--text",
            "Cite exact file paths.",
            "--why",
            "traceability",
            "--as",
            "hollywood",
        ],
    );

    let hs = store::load_hstate(&hdir).unwrap();
    let sup_seq = hs
        .cards
        .values()
        .find(|c| matches!(&c.action, CardAction::HouseRule { text, .. } if text == "Superseded text."))
        .unwrap()
        .seq;
    assert_eq!(hs.cards[&sup_seq].state, CardState::Superseded);
    let upd_seq = hs
        .cards
        .values()
        .find(|c| matches!(&c.action, CardAction::HouseRule { text, .. } if text.contains("HTTP calls")))
        .unwrap()
        .seq;
    let add2_seq = hs
        .cards
        .values()
        .find(|c| matches!(&c.action, CardAction::HouseRule { id, .. } if id == "cite-files"))
        .unwrap()
        .seq;

    // Batch apply both non-conflicting cards; neither goes stale on the other!
    ok_args(
        &env,
        &["card", "apply", &format!("c{upd_seq}"), "--as", "user"],
    );
    ok_args(
        &env,
        &["card", "apply", &format!("c{add2_seq}"), "--as", "user"],
    );
    run_hcards(&base, &hdir);
    let r = house_rule::load_rule(&base, "no-mocks").unwrap().unwrap();
    assert_eq!(r.text, "Never mock database queries or HTTP calls.");
    assert!(
        house_rule::load_rule(&base, "cite-files")
            .unwrap()
            .is_some()
    );

    // Propose an update for `no-mocks`, then mutate `no-mocks` via `disable`,
    // making the pending card's base stale -> `card apply` records CardStale!
    ok_args(
        &env,
        &[
            "hollywood",
            "propose",
            "house-rule",
            "--op",
            "update",
            "--id",
            "no-mocks",
            "--roles",
            "actor",
            "--text",
            "Stale update.",
            "--why",
            "race test",
            "--as",
            "hollywood",
        ],
    );
    let stale_seq = store::load_hstate(&hdir).unwrap().last_seq;
    ok_args(&env, &["house-rule", "disable", "no-mocks", "--as", "user"]);
    let apply_out = ok_args(
        &env,
        &["card", "apply", &format!("c{stale_seq}"), "--as", "user"],
    );
    assert!(apply_out.contains("stale"), "{apply_out}");
    let hs = store::load_hstate(&hdir).unwrap();
    assert_eq!(hs.cards[&stale_seq].state, CardState::Stale);

    // Propose `--op retire` (omitting --roles/--text populates full text/scope from existing rule).
    ok_args(
        &env,
        &[
            "hollywood",
            "propose",
            "house-rule",
            "--op",
            "retire",
            "--id",
            "no-mocks",
            "--why",
            "covered in actor prompt",
            "--as",
            "hollywood",
        ],
    );
    let retire_seq = store::load_hstate(&hdir).unwrap().last_seq;
    let (events, _) = store::load_hevents(&hdir).unwrap();
    let retire_ev = events.iter().find(|e| e.seq == retire_seq).unwrap();
    match &retire_ev.kind {
        HollywoodKind::CardProposed { action, .. } => match action {
            CardAction::HouseRule {
                op, roles, text, ..
            } => {
                assert_eq!(*op, HouseRuleOp::Retire);
                assert!(!roles.is_empty());
                assert_eq!(text, "Never mock database queries or HTTP calls.");
            }
            other => panic!("unexpected action: {other:?}"),
        },
        other => panic!("unexpected event: {other:?}"),
    }
    ok_args(
        &env,
        &["card", "apply", &format!("c{retire_seq}"), "--as", "user"],
    );
    run_hcards(&base, &hdir);
    assert!(house_rule::load_rule(&base, "no-mocks").unwrap().is_none());
}

#[test]
fn commands_list_show_are_readable_and_writes_are_person_only() {
    let (s1, env) = scratch();
    let base = s1.dir.to_path_buf();

    let add = CardAction::HouseRule {
        id: "run-fmt".into(),
        op: HouseRuleOp::Add,
        roles: vec!["actor".into()],
        kinds: Some(vec![StudioKind::Feature]),
        text: "Run cargo fmt before deliver.".into(),
        why: "clean diffs".into(),
    };
    house_rule::apply_card(&base, 1, &add, 1000).unwrap();

    // `list` and `show` work for non-user callers too.
    let list_hw = ok_args(&env, &["house-rule", "list", "--as", "hollywood"]);
    assert!(list_hw.contains("run-fmt"), "{list_hw}");
    assert!(
        list_hw.contains("Run cargo fmt before deliver."),
        "{list_hw}"
    );

    let show_actor = ok_args(
        &env,
        &["house-rule", "show", "run-fmt", "--as", "actor-t1-c1"],
    );
    assert!(show_actor.contains("run-fmt"), "{show_actor}");
    assert!(show_actor.contains("feature"), "{show_actor}");
    assert!(show_actor.contains("enabled: true"), "{show_actor}");

    // Writes refuse any non-user `--as <role>` and `BACKLOT_ROLE`.
    for verb in ["disable", "enable", "remove"] {
        for bad_role in ["hollywood", "producer", "director", "actor-t1-c1"] {
            let err = refused_args(&env, &["house-rule", verb, "run-fmt", "--as", bad_role]);
            assert!(
                !err.is_empty(),
                "expected refusal for {verb} --as {bad_role}"
            );
        }
        let mut vars = env.vars.clone();
        vars.insert("BACKLOT_ROLE".into(), "director".into());
        let env_role = Env { vars };
        let err = refused_args(&env_role, &["house-rule", verb, "run-fmt", "--as", "user"]);
        assert!(!err.is_empty(), "expected BACKLOT_ROLE refusal for {verb}");
    }

    // Person writes succeed.
    ok_args(&env, &["house-rule", "disable", "run-fmt", "--as", "user"]);
    assert!(
        !house_rule::load_rule(&base, "run-fmt")
            .unwrap()
            .unwrap()
            .enabled
    );

    ok_args(&env, &["house-rule", "enable", "run-fmt", "--as", "user"]);
    assert!(
        house_rule::load_rule(&base, "run-fmt")
            .unwrap()
            .unwrap()
            .enabled
    );

    ok_args(&env, &["house-rule", "remove", "run-fmt", "--as", "user"]);
    assert!(house_rule::load_rule(&base, "run-fmt").unwrap().is_none());
}

fn actor_ident() -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn start_role(role: &str, kind: RoleKind, studio: &str) -> Start {
    Start {
        role: role.into(),
        kind,
        task: (kind == RoleKind::Actor).then(|| "t1".into()),
        terminal: format!("bl-{studio}-{role}"),
        actor: actor_ident(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: true,
        resume: None,
    }
}

async fn fake_send_stage(base: &Path, sent: Arc<Mutex<Vec<(String, String)>>>) -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let _: Value = serde_json::from_slice(&hello).unwrap();
        write
            .write_all(
                serde_json::to_string(&json!({
                    "jsonrpc": "2.0", "id": 0,
                    "result": {
                        "generation": 1, "version": "fake-core 0.0",
                        "framed": true,
                        "core": {"id": "core-1", "name": "fake"},
                        "methods": ["terminal.send"], "features": [],
                    }
                }))
                .unwrap()
                .as_bytes(),
            )
            .await
            .unwrap();
        write.write_all(b"\n").await.unwrap();
        while let Ok(Some(frame)) = reader.read_frame().await {
            if frame.channel != 0 || frame.kind != Kind::Data {
                continue;
            }
            let req: Value = serde_json::from_slice(&frame.payload).unwrap();
            if req["method"].as_str() == Some("terminal.send") {
                let term = req["params"]["terminal"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let text = req["params"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                sent.lock().unwrap().push((term, text));
                let reply = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0", "id": req["id"], "result": { "sent": true }
                }))
                .unwrap();
                write
                    .write_all(&Frame::data(0, reply).encode())
                    .await
                    .unwrap();
            }
        }
    });
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage
}

#[test]
fn prompt_scoping_disabled_revision_and_hash_stability() {
    let (s1, env) = scratch();
    let base = s1.dir.to_path_buf();
    let cast = fixture(
        &s1,
        "cast.toml",
        &CAST_TOML
            .replace("runner-p", "fake")
            .replace("runner-d", "fake")
            .replace("runner-w", "fake")
            .replace("runner-a", "fake")
            .replace("runner-b", "fake"),
    );
    ok_args(
        &env,
        &[
            "studio",
            "new",
            "--title",
            "Fix shop",
            "--repo",
            "/home/user/acme-shop",
            "--cast",
            &cast,
            "--kind",
            "fix",
        ],
    );
    let sdir = store::studio_dir(&base, "acme-shop");
    let state = store::load_state(&sdir).unwrap();

    // Add matching, non-matching kind, actor, hollywood, and disabled rules.
    house_rule::apply_card(
        &base,
        1,
        &CardAction::HouseRule {
            id: "dir-fix".into(),
            op: HouseRuleOp::Add,
            roles: vec!["director".into()],
            kinds: Some(vec![StudioKind::Fix]),
            text: "Verify bug repro before casting fix.".into(),
            why: "fix discipline".into(),
        },
        1000,
    )
    .unwrap();
    house_rule::apply_card(
        &base,
        2,
        &CardAction::HouseRule {
            id: "dir-feat".into(),
            op: HouseRuleOp::Add,
            roles: vec!["director".into()],
            kinds: Some(vec![StudioKind::Feature]),
            text: "Feature-only note.".into(),
            why: "feature scope".into(),
        },
        1000,
    )
    .unwrap();
    house_rule::apply_card(
        &base,
        3,
        &CardAction::HouseRule {
            id: "dir-off".into(),
            op: HouseRuleOp::Add,
            roles: vec!["director".into()],
            kinds: None,
            text: "Disabled should vanish.".into(),
            why: "test disable".into(),
        },
        1000,
    )
    .unwrap();
    house_rule::disable_rule(&base, "dir-off").unwrap();
    house_rule::apply_card(
        &base,
        4,
        &CardAction::HouseRule {
            id: "actor-all".into(),
            op: HouseRuleOp::Add,
            roles: vec!["actor".into()],
            kinds: None,
            text: "Run unit test before deliver.".into(),
            why: "actor discipline".into(),
        },
        1000,
    )
    .unwrap();
    house_rule::apply_card(
        &base,
        5,
        &CardAction::HouseRule {
            id: "hw-rule".into(),
            op: HouseRuleOp::Add,
            roles: vec!["hollywood".into()],
            kinds: None,
            text: "Surface blockers quickly.".into(),
            why: "hollywood rule".into(),
        },
        1000,
    )
    .unwrap();

    let dir_start = start_role("director", RoleKind::Director, "acme-shop");
    let dir_file = prompts::prepare(&sdir, "acme-shop", &dir_start, &state).unwrap();
    let dir_text = fs::read_to_string(&dir_file).unwrap();
    assert!(
        dir_text.contains("## House rules (revision 4)"),
        "{dir_text}"
    );
    assert!(dir_text.contains("Verify bug repro before casting fix."));
    assert!(!dir_text.contains("Feature-only note."));
    assert!(!dir_text.contains("Disabled should vanish."));
    assert!(!dir_text.contains("Surface blockers quickly."));

    // Machine roles share `render_prompt` via `machine_view`, so they receive the same section.
    let mview = prompts::machine_view(
        &sdir,
        "/home/user/acme-shop",
        "/tmp/mirror/studio",
        &dir_start,
        &state,
        None,
    );
    let rendered_machine = prompts::render_prompt("acme-shop", &dir_start, &state, &mview);
    assert!(rendered_machine.contains("## House rules (revision 4)"));
    assert!(rendered_machine.contains("Verify bug repro before casting fix."));

    let actor_start = start_role("actor-t1-c1", RoleKind::Actor, "acme-shop");
    let actor_file = prompts::prepare(&sdir, "acme-shop", &actor_start, &state).unwrap();
    let actor_text = fs::read_to_string(&actor_file).unwrap();
    assert!(actor_text.contains("Run unit test before deliver."));
    assert!(!actor_text.contains("Verify bug repro"));

    let (agents, _) = crate::hwcli::agents_md_for(&base);
    assert!(agents.contains("## House rules (revision 6)"), "{agents}");
    assert!(agents.contains("Surface blockers quickly."));
    assert!(!agents.contains("Verify bug repro"));

    // Hash stability: adding a non-matching rule (writer) must keep director's hash unchanged.
    let hash_before = prompts::file_sha256(&dir_file).unwrap();
    let identity_before = prompts::prepare_hashed(&sdir, "acme-shop", &dir_start, &state)
        .unwrap()
        .hash;
    house_rule::apply_card(
        &base,
        6,
        &CardAction::HouseRule {
            id: "writer-only".into(),
            op: HouseRuleOp::Add,
            roles: vec!["writer".into()],
            kinds: None,
            text: "Keep plan under 5 tasks.".into(),
            why: "writer scope".into(),
        },
        1000,
    )
    .unwrap();
    let dir_file_2 = prompts::prepare(&sdir, "acme-shop", &dir_start, &state).unwrap();
    let hash_non_matching = prompts::file_sha256(&dir_file_2).unwrap();
    assert_eq!(hash_before, hash_non_matching);
    let identity_non_matching = prompts::prepare_hashed(&sdir, "acme-shop", &dir_start, &state)
        .unwrap()
        .hash;
    assert_eq!(identity_before, identity_non_matching);

    // Updating a matching rule changes director's prompt hash and revision heading.
    house_rule::apply_card(
        &base,
        7,
        &CardAction::HouseRule {
            id: "dir-fix".into(),
            op: HouseRuleOp::Update,
            roles: vec!["director".into()],
            kinds: Some(vec![StudioKind::Fix]),
            text: "Always include regression test in fix brief.".into(),
            why: "updated".into(),
        },
        2000,
    )
    .unwrap();
    let dir_file_3 = prompts::prepare(&sdir, "acme-shop", &dir_start, &state).unwrap();
    let hash_after = prompts::file_sha256(&dir_file_3).unwrap();
    assert_ne!(hash_before, hash_after);
    let identity_after = prompts::prepare_hashed(&sdir, "acme-shop", &dir_start, &state)
        .unwrap()
        .hash;
    assert_ne!(
        identity_before, identity_after,
        "a matching house-rule edit must change the prompt hash"
    );
    let dir_text_3 = fs::read_to_string(&dir_file_3).unwrap();
    assert!(
        dir_text_3.contains("## House rules (revision 8)"),
        "{dir_text_3}"
    );
    assert!(dir_text_3.contains("Always include regression test in fix brief."));
}

#[test]
fn live_notice_idle_gated_per_role_and_no_repeat_after_restart() {
    let (s1, env) = scratch();
    let base = s1.dir.to_path_buf();
    let cast = fixture(
        &s1,
        "cast.toml",
        &CAST_TOML
            .replace("runner-p", "fake")
            .replace("runner-d", "fake")
            .replace("runner-w", "fake")
            .replace("runner-a", "fake")
            .replace("runner-b", "fake"),
    );
    ok_args(
        &env,
        &[
            "studio",
            "new",
            "--title",
            "Live rules",
            "--repo",
            "/home/user/acme-shop",
            "--cast",
            &cast,
            "--kind",
            "fix",
        ],
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async move {
        let sdir = store::studio_dir(&base, "acme-shop");
        let hdir = store::hollywood_dir(&base);
        fs::create_dir_all(&hdir).unwrap();

        // Mark director and writer as live in studio ledger.
        let wall = crate::live::now_ms();
        for (role, addr) in [("director", "t-dir"), ("writer", "t-wri")] {
            store::append::<(), _>(&sdir, |_, _| {
                Ok(store::Pending {
                    event: backlot_model::NewEvent::new(
                        EventBy::role("stage"),
                        EventKind::RoleStarted {
                            role: role.into(),
                            terminal: Some(addr.into()),
                            actor: Some(actor_ident()),
                            session_id: Some(format!("s-{role}")),
                            prompt_hash: None,
                            reason: None,
                            prompt_bytes: None,
                            compact_tokens: None,
                        },
                    ),
                    files: Vec::new(),
                })
            })
            .unwrap();
        }
        // Also mark hollywood as live.
        store::append_hollywood(&hdir, |_, _| {
            Ok::<_, std::convert::Infallible>(store::HPending {
                event: backlot_model::hollywood::NewHollywoodEvent::new(
                    EventBy::role("stage"),
                    HollywoodKind::RoleState {
                        state: RoleMotion::Started,
                        terminal: Some("t-hw".into()),
                        actor: Some(actor_ident()),
                        session_id: None,
                        reason: None,
                    },
                ),
                files: Vec::new(),
            })
        })
        .unwrap();

        let sent = Arc::new(Mutex::new(Vec::new()));
        let stage = fake_send_stage(&base, sent.clone()).await;
        let terms = vec![
            LiveTerminal {
                name: "bl-acme-shop-director".into(),
                address: "t-dir".into(),
                ..Default::default()
            },
            LiveTerminal {
                name: "bl-acme-shop-writer".into(),
                address: "t-wri".into(),
                ..Default::default()
            },
            LiveTerminal {
                name: HOLLYWOOD_TERMINAL.into(),
                address: "t-hw".into(),
                ..Default::default()
            },
        ];

        // Seed house rule scoped ONLY to director and hollywood (writer rule set unchanged).
        house_rule::apply_card(
            &base,
            1,
            &CardAction::HouseRule {
                id: "dir-only".into(),
                op: HouseRuleOp::Add,
                roles: vec!["director".into(), "hollywood".into()],
                kinds: None,
                text: "Check edge cases first.".into(),
                why: "thoroughness".into(),
            },
            wall,
        )
        .unwrap();

        // Director is Working (NOT idle), writer is Waiting (idle) -> nothing sent to either!
        stage
            .work
            .borrow_mut()
            .insert(("acme-shop".into(), "director".into()), Work::Working);
        stage
            .work
            .borrow_mut()
            .insert(("acme-shop".into(), "writer".into()), Work::Waiting);
        stage.screens.borrow_mut().insert(
            ("acme-shop".into(), "writer".into()),
            Screen {
                text: "> ".into(),
                same_since_ms: wall,
                at_ms: wall + 20_000,
            },
        );
        let sstate = store::load_state(&sdir).unwrap();
        stage
            .deliver("acme-shop", &sdir, &sstate, &terms, wall + 20_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(
            sent.lock().unwrap().is_empty(),
            "sent while busy: {:?}",
            sent.lock().unwrap()
        );

        // Now director becomes Waiting & stable -> receives exactly ONE message.
        stage
            .work
            .borrow_mut()
            .insert(("acme-shop".into(), "director".into()), Work::Waiting);
        stage.screens.borrow_mut().insert(
            ("acme-shop".into(), "director".into()),
            Screen {
                text: "> ".into(),
                same_since_ms: wall,
                at_ms: wall + 30_000,
            },
        );
        let sstate = store::load_state(&sdir).unwrap();
        stage
            .deliver("acme-shop", &sdir, &sstate, &terms, wall + 30_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        // Second tick reaps MessageDelivered and verifies no repeat send.
        let sstate = store::load_state(&sdir).unwrap();
        stage
            .deliver("acme-shop", &sdir, &sstate, &terms, wall + 35_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        let sstate = store::load_state(&sdir).unwrap();
        let queued_hr: Vec<_> = sstate
            .messages
            .iter()
            .filter(|m| m.purpose.as_deref() == Some("house_rules"))
            .collect();
        assert_eq!(queued_hr.len(), 1, "{queued_hr:?}");
        assert_eq!(queued_hr[0].source_seq, None, "{queued_hr:?}");
        assert_eq!(
            queued_hr[0].file.as_deref(),
            Some("messages/house-rules-rev1-director.md"),
            "{queued_hr:?}"
        );
        // Simulate stage restart -> must NOT repeat!
        let restarted = fake_send_stage(&base, sent.clone()).await;
        restarted
            .work
            .borrow_mut()
            .insert(("acme-shop".into(), "director".into()), Work::Waiting);
        restarted.screens.borrow_mut().insert(
            ("acme-shop".into(), "director".into()),
            Screen {
                text: "> ".into(),
                same_since_ms: wall,
                at_ms: wall + 40_000,
            },
        );
        let sstate = store::load_state(&sdir).unwrap();
        restarted
            .deliver("acme-shop", &sdir, &sstate, &terms, wall + 40_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        let sent_dir: Vec<_> = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| t == "t-dir" || t == "bl-acme-shop-director")
            .cloned()
            .collect();
        let sent_wri: Vec<_> = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| t == "t-wri" || t == "bl-acme-shop-writer")
            .cloned()
            .collect();
        assert_eq!(sent_dir.len(), 1, "expected 1 send, got {sent_dir:?}");
        assert!(
            sent_dir[0].1.contains("House rules changed (revision 1):"),
            "{}",
            sent_dir[0].1
        );
        assert!(
            sent_dir[0].1.contains("Check edge cases first."),
            "{}",
            sent_dir[0].1
        );
        assert!(sent_wri.is_empty(), "writer should get none: {sent_wri:?}");
        let notified_mode = fs::metadata(house_rule::rules_dir(&base).join(".notified.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(notified_mode, 0o600);

        // Retire rule -> idle director receives retired id in revision 2 notice.
        house_rule::apply_card(
            &base,
            2,
            &CardAction::HouseRule {
                id: "dir-only".into(),
                op: HouseRuleOp::Retire,
                roles: vec!["director".into(), "hollywood".into()],
                kinds: None,
                text: "Check edge cases first.".into(),
                why: "done".into(),
            },
            wall + 45_000,
        )
        .unwrap();
        let sstate = store::load_state(&sdir).unwrap();
        restarted
            .deliver("acme-shop", &sdir, &sstate, &terms, wall + 50_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let sstate = store::load_state(&sdir).unwrap();
        restarted
            .deliver("acme-shop", &sdir, &sstate, &terms, wall + 55_000)
            .await
            .unwrap();
        let dir_msgs: Vec<_> = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| t == "t-dir" || t == "bl-acme-shop-director")
            .cloned()
            .collect();
        assert_eq!(dir_msgs.len(), 2, "{dir_msgs:?}");
        assert!(dir_msgs[1].1.contains("House rules changed (revision 2):"));
        assert!(dir_msgs[1].1.contains("dir-only"));

        // Verify payload-path dedup prevents re-queuing even if .notified.json lags at rev 1.
        let sstate_after_rev2 = store::load_state(&sdir).unwrap();
        let rev2_hr: Vec<_> = sstate_after_rev2
            .messages
            .iter()
            .filter(|m| {
                m.purpose.as_deref() == Some("house_rules")
                    && m.file.as_deref() == Some("messages/house-rules-rev2-director.md")
            })
            .collect();
        assert_eq!(rev2_hr.len(), 1, "{rev2_hr:?}");
        assert_eq!(rev2_hr[0].source_seq, None);
        let notified_file = house_rule::rules_dir(&base).join(".notified.json");
        let saved_notified = fs::read(&notified_file).unwrap();
        fs::write(
            &notified_file,
            r#"{"studios":{"acme-shop":{"director":1}},"hollywood":0}"#,
        )
        .unwrap();
        assert!(
            house_rule::owed_studio_notices(&base, "acme-shop", &sstate_after_rev2, &terms)
                .unwrap()
                .is_empty(),
            "payload path messages/house-rules-rev2-director.md should dedup"
        );
        fs::write(&notified_file, saved_notified).unwrap();
        fs::set_permissions(&notified_file, fs::Permissions::from_mode(0o600)).unwrap();

        // Hollywood live notice check across idle gate & restart: add a hollywood rule at rev 3.
        house_rule::apply_card(
            &base,
            3,
            &CardAction::HouseRule {
                id: "hw-live".into(),
                op: HouseRuleOp::Add,
                roles: vec!["hollywood".into()],
                kinds: None,
                text: "Highlight user escalations promptly.".into(),
                why: "live hw test".into(),
            },
            wall + 58_000,
        )
        .unwrap();
        let hp = hkey();
        let h_stage = fake_send_stage(&base, sent.clone()).await;
        h_stage.work.borrow_mut().insert(hp.clone(), Work::Waiting);
        h_stage.screens.borrow_mut().insert(
            hp.clone(),
            Screen {
                text: "> ".into(),
                same_since_ms: wall,
                at_ms: wall + 60_000,
            },
        );
        // Queue at +60s, defer +6s -> deliver at +66s.
        h_stage
            .hdeliver(&hdir, &terms, wall + 60_000)
            .await
            .unwrap();
        h_stage.screens.borrow_mut().insert(
            hp.clone(),
            Screen {
                text: "> ".into(),
                same_since_ms: wall,
                at_ms: wall + 66_000,
            },
        );
        h_stage
            .hdeliver(&hdir, &terms, wall + 66_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        // Harvest completed send so `message.delivered` lands before restart.
        h_stage
            .hdeliver(&hdir, &terms, wall + 68_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        // Re-tick & restart stage -> must not repeat Hollywood notice.
        let h_stage_restarted = fake_send_stage(&base, sent.clone()).await;
        h_stage_restarted
            .work
            .borrow_mut()
            .insert(hp.clone(), Work::Waiting);
        h_stage_restarted.screens.borrow_mut().insert(
            hp.clone(),
            Screen {
                text: "> ".into(),
                same_since_ms: wall,
                at_ms: wall + 75_000,
            },
        );
        h_stage_restarted
            .hdeliver(&hdir, &terms, wall + 75_000)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        let hw_msgs: Vec<_> = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| t == HOLLYWOOD_TERMINAL || t == "t-hw")
            .cloned()
            .collect();
        assert_eq!(hw_msgs.len(), 1, "expected 1 hw message: {hw_msgs:?}");
        assert!(
            hw_msgs[0].1.contains("House rules changed (revision 3):"),
            "{}",
            hw_msgs[0].1
        );
        assert!(
            hw_msgs[0]
                .1
                .contains("Highlight user escalations promptly."),
            "{}",
            hw_msgs[0].1
        );
        let hstate = store::load_hstate(&hdir).unwrap();
        let hw_hr: Vec<_> = hstate
            .messages
            .iter()
            .filter(|m| crate::hnotice::label(m) == Some("house-rules"))
            .collect();
        assert_eq!(hw_hr.len(), 1, "{hw_hr:?}");
        assert_eq!(hw_hr[0].source_seq, None, "{hw_hr:?}");

        // Verify stale_reason still supersedes older house_rules messages when source_seq is None.
        let mut stale_test_state = backlot_model::state::StudioState::default();
        backlot_model::state::apply(
            &mut stale_test_state,
            &backlot_model::NewEvent::new(
                EventBy::role("user"),
                backlot_model::testkit::studio_kind(),
            )
            .stamp(1, 1),
        );
        let older = backlot_model::state::Message {
            seq: 10,
            from: "stage".into(),
            to: "director".into(),
            file: Some("messages/house-rules-rev1-director.md".into()),
            purpose: Some("house_rules".into()),
            source_seq: None,
            for_role: None,
            delivered: false,
            dropped: false,
            dropped_reason: None,
            ts_ms: 10,
            via: None,
            delivered_ms: None,
            prompt: None,
        };
        let newer = backlot_model::state::Message {
            seq: 11,
            file: Some("messages/house-rules-rev2-director.md".into()),
            ..older.clone()
        };
        stale_test_state.messages.push(older.clone());
        stale_test_state.messages.push(newer);
        assert_eq!(
            crate::stale::stale_reason(&stale_test_state, &older),
            Some("superseded by newer house rules")
        );
    });
}
