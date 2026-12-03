//! Tests for `backlot hollywood coach` and `backlot studio coach` (Commit 2).

use std::collections::BTreeMap;
use std::fs;

use backlot_model::hollywood::HollywoodKind;
use backlot_model::{EventKind, hollywood};

use crate::args::{Common, TextSource, parse};
use crate::cli::{Env, Fail};
use crate::cli_testkit::*;
use crate::hcoach_cmd::{self, COACH_COOLDOWN_MS};
use crate::store;

fn req_seqs(scratch: &Scratch, studio: &str) -> Vec<u64> {
    let (events, _) = store::load_events(&store::studio_dir(&scratch.dir, studio)).unwrap();
    events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::ReqVersion { .. }))
        .map(|e| e.seq)
        .collect()
}

fn setup_two_reqs() -> (Scratch, Env, u64, u64) {
    let (scratch, env) = scratch();
    let cast = fixture(
        &scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{CAST_TOML}"),
    );
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let r1 = fixture(&scratch, "r1.md", "# req 1\nfirst\n");
    let r2 = fixture(&scratch, "r2.md", "# req 2\nsecond\n");
    ok(
        &env,
        &format!("req revise --file {r1} --summary one --as producer"),
    );
    ok(
        &env,
        &format!("req revise --file {r2} --summary two --as producer"),
    );
    let seqs = req_seqs(&scratch, "acme-shop");
    assert_eq!(seqs.len(), 2);
    (scratch, env, seqs[0], seqs[1])
}

fn hw_env(base_env: &Env) -> Env {
    let mut vars = base_env.vars.clone();
    vars.insert("BACKLOT_ROLE".into(), "hollywood".into());
    vars.remove("BACKLOT_STUDIO");
    Env { vars }
}

fn hw_common(studio: &str) -> Common {
    Common {
        studio: Some(studio.into()),
        role: Some("hollywood".into()),
        ..Common::default()
    }
}

#[test]
fn hollywood_coach_queues_message_and_mirrors_to_hollywood_ledger() {
    let _g = STAGE_LOCK.lock().unwrap();
    let (scratch, env, seq1, seq2) = setup_two_reqs();
    let h_env = hw_env(&env);

    // `--stdin` delivery via `run_stdin`.
    let args: Vec<String> = vec![
        "hollywood",
        "coach",
        "--studio",
        "acme-shop",
        "--to",
        "writer",
        "--about",
        &seq1.to_string(),
        "--signal",
        "unverified_delivery",
        "--stdin",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let out = crate::cli_testkit::run_stdin_no_role_ancestor(
        &args,
        &h_env,
        Some("check scripts before verdict\n"),
    )
    .expect("stdin coach succeeds");
    assert!(out.contains("message.queued"), "{out}");

    // `--text` delivery via `run_stdin`.
    let args2: Vec<String> = vec![
        "hollywood",
        "coach",
        "--studio",
        "acme-shop",
        "--to",
        "producer",
        "--about",
        &seq2.to_string(),
        "--signal",
        "open_producer_ask",
        "--text",
        "answer the open ask\n",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    crate::cli_testkit::run_stdin_no_role_ancestor(&args2, &h_env, None)
        .expect("text coach succeeds");

    let coach_file = fixture(&scratch, "coach-note.md", "file body note\n");
    let args3: Vec<String> = vec![
        "hollywood",
        "coach",
        "--studio",
        "acme-shop",
        "--to",
        "director",
        "--about",
        &seq2.to_string(),
        "--signal",
        "rework_spiral",
        "--file",
        &coach_file,
    ]
    .into_iter()
    .map(String::from)
    .collect();
    crate::cli_testkit::run_stdin_no_role_ancestor(&args3, &h_env, None)
        .expect("file coach succeeds");

    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let s_state = store::load_state(&sdir).unwrap();
    let queued: Vec<_> = s_state
        .messages
        .iter()
        .filter(|m| m.purpose.as_deref() == Some("coach"))
        .collect();
    assert_eq!(queued.len(), 3);
    assert_eq!(queued[0].to, "writer");
    assert_eq!(queued[0].from, "hollywood");
    assert_eq!(queued[0].source_seq, Some(seq1));
    let body0 = fs::read_to_string(sdir.join(queued[0].file.as_ref().unwrap())).unwrap();
    assert_eq!(body0, "check scripts before verdict\n");
    assert_eq!(queued[1].to, "producer");
    assert_eq!(queued[1].source_seq, Some(seq2));
    assert_eq!(queued[2].to, "director");
    let body2 = fs::read_to_string(sdir.join(queued[2].file.as_ref().unwrap())).unwrap();
    assert_eq!(body2, "file body note\n");

    let hdir = store::hollywood_dir(&scratch.dir);
    let (hevents, _) = store::load_hevents(&hdir).unwrap();
    let hstate = hollywood::replay(&hevents);
    let sent: Vec<_> = hstate
        .messages
        .iter()
        .filter(|m| m.purpose.as_deref() == Some("coach"))
        .collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0].to, "writer");
    assert_eq!(sent[0].studio.as_deref(), Some("acme-shop"));
    assert_eq!(sent[0].source_seq, Some(seq1));
    assert_eq!(sent[0].signal.as_deref(), Some("unverified_delivery"));
    let hbody0 = fs::read_to_string(hdir.join(sent[0].file.as_ref().unwrap())).unwrap();
    assert_eq!(hbody0, "check scripts before verdict\n");
    assert_eq!(sent[1].signal.as_deref(), Some("open_producer_ask"));
    assert!(matches!(
        &hevents[1].kind,
        HollywoodKind::MessageSent { purpose: Some(p), signal: Some(s), .. }
        if p == "coach" && s == "open_producer_ask"
    ));
}

#[test]
fn hollywood_coach_refuses_invalid_signal_and_non_hollywood_caller() {
    let (_scratch, env, seq1, _) = setup_two_reqs();

    let bad_sig = vec![
        "hollywood".into(),
        "coach".into(),
        "--studio".into(),
        "acme-shop".into(),
        "--to".into(),
        "writer".into(),
        "--about".into(),
        seq1.to_string(),
        "--signal".into(),
        "unknown_sig".into(),
        "--text".into(),
        "hi".into(),
    ];
    let err = parse(&bad_sig).err().expect("bad signal fails");
    assert!(matches!(err, Fail::Usage(m) if m.contains("invalid --signal")));

    // User caller (no `--as`) must be refused.
    let err = crate::cli_testkit::run_stdin_no_role_ancestor(
        &[
            "hollywood".into(),
            "coach".into(),
            "--studio".into(),
            "acme-shop".into(),
            "--to".into(),
            "writer".into(),
            "--about".into(),
            seq1.to_string(),
            "--signal".into(),
            "other".into(),
            "--text".into(),
            "check scripts".into(),
        ],
        &env,
        None,
    )
    .unwrap_err();
    assert!(matches!(err, Fail::Refused(m) if m.contains("only hollywood")));

    // Studio role caller (producer) must be refused.
    let mut prod_vars = BTreeMap::new();
    prod_vars.insert(
        "BACKLOT_STATE_DIR".into(),
        env.vars["BACKLOT_STATE_DIR"].clone(),
    );
    prod_vars.insert("BACKLOT_ROLE".into(), "producer".into());
    prod_vars.insert("BACKLOT_STUDIO".into(), "acme-shop".into());
    let prod_env = Env { vars: prod_vars };
    let err = crate::cli_testkit::run_stdin_no_role_ancestor(
        &[
            "hollywood".into(),
            "coach".into(),
            "--studio".into(),
            "acme-shop".into(),
            "--to".into(),
            "writer".into(),
            "--about".into(),
            seq1.to_string(),
            "--signal".into(),
            "other".into(),
            "--text".into(),
            "check scripts".into(),
        ],
        &prod_env,
        None,
    )
    .unwrap_err();
    assert!(matches!(err, Fail::Refused(_)));
}

#[test]
fn hollywood_coach_enforces_ten_minute_cooldown_per_studio_and_seat() {
    let (scratch, env, seq1, seq2) = setup_two_reqs();
    // Third requirement seq so the writer receives two non-duplicate sends.
    let r3 = fixture(&scratch, "r3.md", "# req 3\nthird\n");
    ok(
        &env,
        &format!("req revise --file {r3} --summary three --as producer"),
    );
    let seq3 = *req_seqs(&scratch, "acme-shop").last().unwrap();

    // Second studio to prove cooldown does not leak across studios.
    let cast = fixture(
        &scratch,
        "cast2.toml",
        &format!("design_gate = \"off\"\n{CAST_TOML}"),
    );
    let mut other_vars = env.vars.clone();
    other_vars.remove("BACKLOT_STUDIO");
    let other_env = Env { vars: other_vars };
    ok(
        &other_env,
        &format!(
            "studio new --studio other-shop --title Other --repo /home/user/other-shop --cast {cast}"
        ),
    );
    let r_other = fixture(&scratch, "r_other.md", "# req other\n");
    ok(
        &other_env,
        &format!("req revise --studio other-shop --file {r_other} --summary other --as producer"),
    );
    let o_seq1 = req_seqs(&scratch, "other-shop")[0];

    let h_env = hw_env(&env);
    let common = hw_common("acme-shop");
    let t0 = 1_700_000_000_000u64;

    // 1. Writer coached at t0 -> succeeds.
    hcoach_cmd::run_at(
        &scratch.dir,
        &common,
        &h_env,
        "writer".into(),
        seq1,
        "unverified_delivery".into(),
        TextSource::Text("first coach".into()),
        Some(t0),
    )
    .expect("initial coach succeeds");

    // 2. Same (acme-shop, writer) at t0 + 599_999 -> refused by cooldown.
    let err = hcoach_cmd::run_at(
        &scratch.dir,
        &common,
        &h_env,
        "writer".into(),
        seq2,
        "unverified_delivery".into(),
        TextSource::Text("too soon".into()),
        Some(t0 + COACH_COOLDOWN_MS - 1),
    )
    .unwrap_err();
    assert!(
        matches!(err, Fail::Refused(ref m) if m.contains("cooldown")),
        "{err:?}"
    );

    // 3. Different seat (acme-shop, director) at t0 + 1_000 -> succeeds.
    hcoach_cmd::run_at(
        &scratch.dir,
        &common,
        &h_env,
        "director".into(),
        seq1,
        "rework_spiral".into(),
        TextSource::Text("different seat".into()),
        Some(t0 + 1_000),
    )
    .expect("different seat bypasses writer cooldown");

    // 4. Different studio (other-shop, writer) at t0 + 2_000 -> succeeds.
    hcoach_cmd::run_at(
        &scratch.dir,
        &hw_common("other-shop"),
        &h_env,
        "writer".into(),
        o_seq1,
        "other".into(),
        TextSource::Text("other studio".into()),
        Some(t0 + 2_000),
    )
    .expect("different studio bypasses acme-shop cooldown");

    // 5. Same (acme-shop, writer) at exact t0 + COACH_COOLDOWN_MS -> succeeds.
    hcoach_cmd::run_at(
        &scratch.dir,
        &common,
        &h_env,
        "writer".into(),
        seq3,
        "unverified_delivery".into(),
        TextSource::Text("cooldown expired".into()),
        Some(t0 + COACH_COOLDOWN_MS),
    )
    .expect("exact 10m boundary allows next coach");
}

#[test]
fn studio_coach_mute_and_unmute_are_user_only_and_gate_coaching() {
    let (scratch, env, seq1, seq2) = setup_two_reqs();

    // Flag conflicts are usage errors.
    let err = usage(&env, "studio coach --mute --unmute");
    assert!(err.contains("pick one"), "{err}");
    let err = usage(&env, "studio coach");
    assert!(err.contains("missing --mute"), "{err}");

    // Role callers cannot mute or unmute.
    let err = refused(&env, "studio coach --mute --as producer");
    assert!(err.contains("user"), "{err}");

    // User mutes coaching.
    let muted = ok(&env, "studio coach --mute --reason noisy");
    assert!(muted.contains("studio.coach muted"), "{muted}");
    let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    assert!(state.coach_muted);

    // Hollywood coaching refuses while muted.
    let h_env = hw_env(&env);
    let err = hcoach_cmd::run_at(
        &scratch.dir,
        &hw_common("acme-shop"),
        &h_env,
        "writer".into(),
        seq1,
        "unverified_delivery".into(),
        TextSource::Text("while muted".into()),
        Some(1_000_000),
    )
    .unwrap_err();
    assert!(
        matches!(err, Fail::Refused(ref m) if m.contains("muted")),
        "{err:?}"
    );

    // User unmutes coaching -> coaching works again.
    let unmuted = ok(&env, "studio coach --unmute");
    assert!(unmuted.contains("studio.coach unmuted"), "{unmuted}");
    let state = store::load_state(&store::studio_dir(&scratch.dir, "acme-shop")).unwrap();
    assert!(!state.coach_muted);

    hcoach_cmd::run_at(
        &scratch.dir,
        &hw_common("acme-shop"),
        &h_env,
        "writer".into(),
        seq2,
        "unverified_delivery".into(),
        TextSource::Text("after unmute".into()),
        Some(2_000_000),
    )
    .expect("coaching succeeds after unmute");
}
