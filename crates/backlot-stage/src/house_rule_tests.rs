//! Tests for house-rules store, `CardAction::HouseRule`, commands,
//! prompt rendering + hash stability, and live idle-gated delivery.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use backlot_model::event::StudioKind;
use backlot_model::hollywood::{CardAction, CardState, HollywoodKind};
use backlot_model::house_rules::{HouseRuleOp, MAX_ENABLED_RULES, MAX_RULE_CHARS};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::cli::{Env, Fail, run};
use crate::cli_testkit::scratch;
use crate::daemon::Stage;
use crate::house_rule;
use crate::store;

fn run_args(env: &Env, args: &[&str]) -> Result<String, Fail> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    run(&owned, env)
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
