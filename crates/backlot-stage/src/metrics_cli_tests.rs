//! Integration tests for `backlot metrics` and `backlot digest`.

use std::fs;
use std::path::Path;

use backlot_model::event::{
    ApprovalDecision, CheckDecl, Event, EventBy, EventKind, LEDGER_VERSION, PERMISSION_PROMPT,
    RefusalDisposition, TaskStateChange, Verdict,
};
use backlot_model::hollywood::{HollywoodEvent, HollywoodKind, NewHollywoodEvent};
use backlot_model::testkit::{actor, cast, delivered, reviewed, studio_kind, task_created};

use crate::cli_testkit::*;

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1_000_000)
}

pub(super) fn evt(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: LEDGER_VERSION,
        seq,
        ts_ms,
        by: EventBy::role(role),
        kind,
    }
}

pub(super) fn studio_ev(
    seq: u64,
    ts_ms: u64,
    title: &str,
    repo_path: &str,
    checks: Vec<CheckDecl>,
) -> Event {
    let mut kind = studio_kind();
    if let EventKind::StudioCreated {
        title: ref mut t,
        repo: ref mut r,
        checks: ref mut c,
        ..
    } = kind
    {
        *t = title.into();
        *r = repo_path.into();
        *c = checks;
    }
    evt(seq, ts_ms, "user", kind)
}

pub(super) fn write_events(dir: &Path, events: &[Event], raw_tail: Option<&str>) {
    fs::create_dir_all(dir).unwrap();
    let mut out = String::new();
    for e in events {
        out.push_str(&serde_json::to_string(e).unwrap());
        out.push('\n');
    }
    if let Some(line) = raw_tail {
        out.push_str(line);
        out.push('\n');
    }
    fs::write(dir.join("events.jsonl"), out).unwrap();
}

fn write_hevents(dir: &Path, events: &[HollywoodEvent]) {
    fs::create_dir_all(dir).unwrap();
    let mut out = String::new();
    for e in events {
        out.push_str(&serde_json::to_string(e).unwrap());
        out.push('\n');
    }
    fs::write(dir.join("events.jsonl"), out).unwrap();
}

pub(super) fn deliv(seq: u64, ts: u64, task: &str, delivery: u32, commits: &str) -> Event {
    let kind = EventKind::TaskDelivered {
        task: task.into(),
        delivery,
        actor: actor(task),
        commits: commits.into(),
        report: "done".into(),
        requirement_version: 1,
        checks: vec![],
        usage: None,
    };
    evt(seq, ts, &format!("actor-{task}-c1"), kind)
}

fn chk(seq: u64, ts: u64, task: &str, delivery: u32, exit: i32) -> Event {
    let kind = EventKind::TaskChecked {
        task: task.into(),
        delivery,
        name: "test".into(),
        exit_code: Some(exit),
        timed_out: false,
        expect_failed: None,
        output: format!("checks/{task}-d{delivery}.log"),
        duration_ms: 200,
    };
    evt(seq, ts, "stage", kind)
}

pub(super) fn rev(
    seq: u64,
    ts: u64,
    task: &str,
    delivery: u32,
    verdict: Verdict,
    conclusion: &str,
) -> Event {
    let kind = EventKind::TaskReviewed {
        task: task.into(),
        delivery,
        reviewer: "director".into(),
        verdict,
        conclusion: conclusion.into(),
        findings: vec![],
        upstream_changes: vec![],
        supervised: false,
    };
    evt(seq, ts, "director", kind)
}

fn setup_two_studios(scratch: &Scratch, now: u64) {
    let acme_dir = crate::store::studio_dir(&scratch.dir, "acme-shop");
    let beta_dir = crate::store::studio_dir(&scratch.dir, "beta-api");

    let recent = now.saturating_sub(3_600_000);
    let old = now.saturating_sub(10 * 86_400_000);

    fs::create_dir_all(acme_dir.join("tasks/t1")).unwrap();
    fs::write(
        acme_dir.join("tasks/t1/acceptance.md"),
        "# t1\nImplements design v1 §R1 and design v1 §R2.\n",
    )
    .unwrap();

    let decls = vec![CheckDecl::new("test", "cargo test", 60)];
    let acme_events = vec![
        studio_ev(1, old, "acme-shop", "/home/user/acme-shop", decls),
        evt(
            2,
            recent,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "ask".into(),
            },
        ),
        evt(
            3,
            recent + 1_000,
            "director",
            EventKind::TaskCreated {
                task: "t1".into(),
                title: "Build engine".into(),
                task_kind: "code".into(),
                requirement_version: 1,
                acceptance: "tasks/t1/acceptance.md".into(),
                dependencies: vec![],
            },
        ),
        evt(
            4,
            recent + 2_000,
            "director",
            EventKind::MessageQueued {
                to: "writer".into(),
                file: Some("messages/4.md".into()),
                purpose: Some("dispatch".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        evt(
            5,
            recent + 3_000,
            "director",
            EventKind::TaskCast {
                task: "t1".into(),
                candidate: "alice".into(),
                actor: actor("t1"),
                reason: String::new(),
                tier_override: false,
                priority: None,
            },
        ),
        evt(
            6,
            recent + 4_000,
            "director",
            EventKind::MessageQueued {
                to: "actor-t1-c1".into(),
                file: Some("messages/6.md".into()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        deliv(7, recent + 10_000, "t1", 1, "abc123..def456"),
        chk(8, recent + 11_000, "t1", 1, 1),
        rev(
            9,
            recent + 12_000,
            "t1",
            1,
            Verdict::ChangesRequested,
            "add edge test",
        ),
        deliv(10, recent + 20_000, "t1", 2, "def456..7890ab"),
        chk(11, recent + 21_000, "t1", 2, 0),
        rev(12, recent + 24_000, "t1", 2, Verdict::Accepted, "ok"),
        evt(
            13,
            recent + 25_000,
            "stage",
            EventKind::AttentionRaised {
                role: "actor-t1-c1".into(),
                reason: PERMISSION_PROMPT.into(),
                detail: "allow read".into(),
                needs_user: false,
                reset_at_ms: None,
                account: None,
            },
        ),
        evt(
            14,
            recent + 26_000,
            "stage",
            EventKind::AttentionRaised {
                role: "director".into(),
                reason: "rate limited".into(),
                detail: "waiting until 12:00".into(),
                needs_user: false,
                reset_at_ms: Some(recent + 900_000),
                account: None,
            },
        ),
        evt(
            15,
            recent + 27_000,
            "director",
            EventKind::RoleApproval {
                role: "actor-t1-c1".into(),
                decision: ApprovalDecision::Allow,
            },
        ),
        evt(
            16,
            recent + 28_000,
            "stage",
            EventKind::RoleRefused {
                role: "actor-t1-c1".into(),
                task: Some("t1".into()),
                command: "git --version".into(),
                cwd: "/home/user/acme-shop".into(),
                argv: vec!["git".into(), "--version".into()],
                rule: Some("probe".into()),
                disposition: RefusalDisposition::Refused,
                hosts: Vec::new(),
            },
        ),
    ];
    let unknown_line = format!(
        r#"{{"v":1,"seq":17,"ts_ms":{},"by":{{"role":"stage"}},"kind":"future.event.kind","payload":{{"x":1}}}}"#,
        recent + 29_000
    );
    write_events(&acme_dir, &acme_events, Some(&unknown_line));

    let beta_events = vec![
        studio_ev(1, recent, "beta-api", "/home/user/beta-api", vec![]),
        evt(
            2,
            recent + 1_000,
            "director",
            EventKind::TaskCreated {
                task: "b1".into(),
                title: "Blocked task".into(),
                task_kind: "docs".into(),
                requirement_version: 1,
                acceptance: "tasks/b1/missing.md".into(),
                dependencies: vec![],
            },
        ),
        evt(
            3,
            recent + 2_000,
            "director",
            EventKind::TaskState {
                task: "b1".into(),
                state: TaskStateChange::Blocked,
                reason: "awaiting spec".into(),
            },
        ),
    ];
    write_events(&beta_dir, &beta_events, None);

    let hevs = vec![
        NewHollywoodEvent {
            by: EventBy::role("stage"),
            kind: HollywoodKind::MessageSent {
                to: "hollywood".into(),
                studio: Some("acme-shop".into()),
                text: None,
                file: Some("h1.md".into()),
                source_seq: Some(12),
                about: None,
                purpose: None,
                signal: None,
            },
        }
        .stamp(1, recent + 30_000),
        NewHollywoodEvent {
            by: EventBy::role("stage"),
            kind: HollywoodKind::MessageDropped {
                target: 1,
                reason: "stale".into(),
            },
        }
        .stamp(2, recent + 31_000),
    ];
    write_hevents(&crate::store::hollywood_dir(&scratch.dir), &hevs);
}

#[test]
fn metrics_table_fits_100_cols_and_json_matches_ledger_read_only() {
    let (scratch, env) = scratch();
    let now = now_ms();
    setup_two_studios(&scratch, now);

    let acme_log =
        fs::read(crate::store::studio_dir(&scratch.dir, "acme-shop").join("events.jsonl")).unwrap();

    let table = ok(&env, "metrics --all");
    assert!(table.contains("acme-shop"), "{table}");
    assert!(table.contains("beta-api"), "{table}");
    assert!(table.contains("ALL"), "{table}");
    assert!(table.contains("AD-2-1st"), "{table}");
    assert!(table.contains("dir-1st"), "{table}");
    for line in table.lines() {
        assert!(
            line.chars().count() <= 100,
            "line > 100 chars ({}): {line}",
            line.chars().count()
        );
    }

    let json_raw = ok(&env, "metrics --studio acme-shop --since 48h --json");
    let v: serde_json::Value = serde_json::from_str(&json_raw).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["unknown_events_skipped"], 1);
    assert_eq!(v["studios"].as_array().unwrap().len(), 1);
    let s = &v["studios"][0];
    assert_eq!(s["studio"], "acme-shop");
    assert_eq!(s["quality"]["early_tasks"], 1);
    assert_eq!(s["quality"]["changes_requested_reviews"], 1);
    assert_eq!(s["refused"]["total"], 1);
    assert_eq!(s["refused"]["without_probes"], 0);
    assert_eq!(s["hollywood"]["notices_sent"], 1);
    assert_eq!(s["hollywood"]["notices_dropped"], 1);
    // AD-2 supervision fields sit next to today's director-only number.
    assert_eq!(s["supervision"]["delivered_tasks"], 1, "{s}");
    assert_eq!(s["supervision"]["director_first_pass_accepted"], 0);
    assert_eq!(s["supervision"]["first_pass_accepted"], 0);
    assert_eq!(s["supervision"]["send_back_tasks"], 0);
    assert_eq!(s["supervision"]["skipped"], 0);

    let acme_after =
        fs::read(crate::store::studio_dir(&scratch.dir, "acme-shop").join("events.jsonl")).unwrap();
    assert_eq!(acme_log, acme_after);
}

#[test]
fn metrics_counts_superseded_ads_from_decision_bodies() {
    let (scratch, env) = scratch();
    let now = now_ms();
    let dir = crate::store::studio_dir(&scratch.dir, "acme-shop");
    fs::create_dir_all(dir.join("messages")).unwrap();
    fs::write(
        dir.join("messages/8-ad-2.md"),
        "# AD-2\nSupersedes: AD-1\n\nUse JSONB.\n",
    )
    .unwrap();

    let design = |slot: backlot_model::design::DesignSlot| EventKind::DesignEntry {
        version: 1,
        round: 1,
        slot,
        file: "design/v1/r1.md".into(),
        source: None,
        refs: Vec::new(),
        questions: Vec::new(),
        checks: Vec::new(),
    };
    let events = vec![
        studio_ev(
            1,
            now - 10_000,
            "acme-shop",
            "/home/user/acme-shop",
            Vec::new(),
        ),
        evt(
            2,
            now - 9_000,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "spec".into(),
            },
        ),
        evt(
            3,
            now - 8_000,
            "producer",
            EventKind::DesignOpened {
                version: 1,
                round: 1,
                suggest_skip: false,
                reason: None,
                doc_file: "design/v1.md".into(),
            },
        ),
        evt(
            4,
            now - 7_000,
            "writer",
            design(backlot_model::design::DesignSlot::Proposal),
        ),
        evt(
            5,
            now - 6_000,
            "director",
            design(backlot_model::design::DesignSlot::Buildability),
        ),
        evt(
            6,
            now - 5_500,
            "producer",
            design(backlot_model::design::DesignSlot::Summary),
        ),
        evt(
            7,
            now - 5_250,
            "user",
            EventKind::DesignSigned {
                version: 1,
                round: 1,
                mode: backlot_model::design::SignMode::Approved,
                doc_file: "design/v1.md".into(),
                note: None,
            },
        ),
        // After sign-off: an AD supersession is an escape.
        evt(
            8,
            now - 5_000,
            "director",
            EventKind::MessageQueued {
                to: "producer".into(),
                file: Some("messages/8-ad-2.md".into()),
                purpose: Some("decision".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
    ];
    write_events(&dir, &events, None);

    let json_raw = ok(&env, "metrics --studio acme-shop --json");
    let v: serde_json::Value = serde_json::from_str(&json_raw).unwrap();
    assert_eq!(v["studios"][0]["design"]["superseded_ads"], 1, "{v}");
}

#[test]
fn digest_md_and_json_render_matrix_and_checks_none() {
    let (scratch, env) = scratch();
    let now = now_ms();
    setup_two_studios(&scratch, now);

    let md = ok(&env, "digest");
    assert!(md.contains("acme-shop"), "{md}");
    assert!(md.contains("design v1 §R1"), "{md}");
    assert!(md.contains("design v1 §R2"), "{md}");
    assert!(md.contains("def456..7890ab"), "{md}");
    assert!(md.contains("test:pass"), "{md}");
    assert!(md.contains("beta-api"), "{md}");
    assert!(md.contains("checks: none"), "{md}");
    assert!(md.contains("Blocked"), "{md}");

    let json_raw = ok(&env, "digest --studio acme-shop --since 24h --format json");
    let v: serde_json::Value = serde_json::from_str(&json_raw).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["studios"][0]["studio"], "acme-shop");
    assert_eq!(v["studios"][0]["sent_back"].as_array().unwrap().len(), 1);
    assert_eq!(v["studios"][0]["coverage"].as_array().unwrap().len(), 2);
}

#[test]
fn metrics_and_digest_validate_flags() {
    let (_scratch, env) = scratch();
    assert!(usage(&env, "metrics --all --studio acme-shop").contains("--all"));
    assert!(usage(&env, "metrics --since invalid").contains("duration"));
    assert!(usage(&env, "digest --format xml").contains("md|json"));
    assert!(usage(&env, "digest --all --studio acme-shop").contains("--all"));
}

#[test]
fn metrics_calls_streams_full_signals_and_marks_remote_unavailable() {
    let (scratch, env) = scratch();
    let now = now_ms();
    let in_win = now.saturating_sub(300_000); // 5m ago
    let old_ts = now.saturating_sub(2 * 3_600_000); // 2h ago (outside `--since 1h`)

    // Hub studio: build tasks t1 (two casts c1+c2), t2, t3 (all accepted) + audit task t4.
    let mut events = vec![
        studio_ev(1, old_ts, "Shop", "/repo", Vec::new()),
        evt(
            2,
            old_ts + 500,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: "spec v1".into(),
            },
        ),
        evt(
            3,
            old_ts + 1_000,
            "director",
            task_created("t1", "feature", 1),
        ),
        evt(4, in_win, "director", task_created("t2", "feature", 1)),
        evt(
            5,
            in_win + 100,
            "director",
            task_created("t3", "feature", 1),
        ),
        evt(6, in_win + 200, "director", task_created("t4", "audit", 1)),
    ];
    let mut seq = 7u64;
    for (task, role_ts) in [
        ("t1", in_win + 1_000),
        ("t2", in_win + 2_000),
        ("t3", in_win + 3_000),
        ("t4", in_win + 4_000),
    ] {
        events.push(evt(seq, role_ts, "director", cast(task, "actor-a", "a")));
        events.push(evt(
            seq + 1,
            role_ts + 200,
            "actor",
            delivered(task, 1, "a", 1),
        ));
        events.push(evt(
            seq + 2,
            role_ts + 500,
            "director",
            reviewed(task, 1, Verdict::Accepted, Vec::new()),
        ));
        seq += 3;
    }
    let acme_dir = crate::store::studio_dir(&scratch.dir, "acme-shop");
    write_events(&acme_dir, &events, None);

    // Build a `signals.jsonl` > 20 KB for `actor-t1-c1` so `signals::tail` (16 KB) would lose
    // the leading records, proving `backlot metrics` streams the entire file line by line.
    let pad = "x".repeat(200);
    let mut large_sig = String::new();
    // 10 old PreToolUse lines outside `--since 1h` (inside total window!)
    for i in 0..10 {
        large_sig.push_str(&format!(
            "{{\"ts_ms\":{},\"event\":\"PreToolUse\",\"tool_name\":\"bash\",\"pad\":\"{pad}\"}}\n",
            old_ts + i
        ));
    }
    // 100 in-window PreToolUse + 5 UserPromptSubmit + 10 double Stop + 5 PermitAutoAllow (> 24 KB total)
    for i in 0..100 {
        large_sig.push_str(&format!(
            "{{\"ts_ms\":{},\"event\":\"PreToolUse\",\"tool_name\":\"bash\",\"pad\":\"{pad}\"}}\n",
            in_win + 10 + i
        ));
    }
    for i in 0..5 {
        large_sig.push_str(&format!(
            "{{\"ts_ms\":{},\"event\":\"UserPromptSubmit\"}}\n",
            in_win + 200 + i
        ));
        // agy double Stop — must NOT be counted as turns or tool calls!
        large_sig.push_str(&format!(
            "{{\"ts_ms\":{},\"event\":\"Stop\"}}\n",
            in_win + 210 + i
        ));
        large_sig.push_str(&format!(
            "{{\"ts_ms\":{},\"event\":\"Stop\"}}\n",
            in_win + 211 + i
        ));
        large_sig.push_str(&format!(
            "{{\"ts_ms\":{},\"event\":\"PermitAutoAllow\",\"command\":\"ls\"}}\n",
            in_win + 212 + i
        ));
    }
    assert!(
        large_sig.len() > crate::signals::TAIL_BYTES as usize,
        "fixture must exceed 16 KB tail limit (got {})",
        large_sig.len()
    );
    let write_sig = |dir: &Path, role: &str, content: &str| {
        let p = crate::signals::signals_path(dir, role);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    };
    write_sig(&acme_dir, "actor-t1-c1", &large_sig);
    // actor-t1-c2 adds 10 cursor `beforeShellExecution` calls (sum over casts for t1 = 120 total / 110 in 1h).
    let mut c2_sig = String::new();
    for i in 0..10 {
        c2_sig.push_str(&format!(
            "{{\"ts_ms\":{},\"event\":\"beforeShellExecution\"}}\n",
            in_win + 300 + i
        ));
    }
    write_sig(&acme_dir, "actor-t1-c2", &c2_sig);
    // t2 = 10 calls; t3 = 30 calls. Sorted accepted in `--since 1h`: [10, 30, 110] -> p50=30, p90=94, max=110.
    write_sig(
        &acme_dir,
        "actor-t2-c1",
        &(0..10)
            .map(|i| format!("{{\"ts_ms\":{},\"event\":\"PreToolUse\"}}\n", in_win + i))
            .collect::<String>(),
    );
    write_sig(
        &acme_dir,
        "actor-t3-c1",
        &(0..30)
            .map(|i| format!("{{\"ts_ms\":{},\"event\":\"PreToolUse\"}}\n", in_win + i))
            .collect::<String>(),
    );
    // Audit task t4 goes into `audit_actor`.
    write_sig(
        &acme_dir,
        "actor-t4-c1",
        &format!(
            "{{\"ts_ms\":{},\"event\":\"UserPromptSubmit\"}}\n{{\"ts_ms\":{},\"event\":\"PreToolUse\"}}\n{{\"ts_ms\":{},\"event\":\"PreToolUse\"}}\n",
            in_win,
            in_win + 1,
            in_win + 2
        ),
    );
    write_sig(
        &acme_dir,
        "director",
        &format!(
            "{{\"ts_ms\":{},\"event\":\"UserPromptSubmit\"}}\n{{\"ts_ms\":{},\"event\":\"PreToolUse\"}}\n",
            in_win,
            in_win + 1
        ),
    );

    // Remote machine studio (`machine: Some("host-b")`) -> must report `null` / `n/a`, never `0`.
    let mut remote_created = studio_ev(1, in_win, "Remote", "/repo", Vec::new());
    if let EventKind::StudioCreated { machine, .. } = &mut remote_created.kind {
        *machine = Some("host-b".into());
    }
    write_events(
        &crate::store::studio_dir(&scratch.dir, "remote-box"),
        &[remote_created],
        None,
    );

    // Hollywood `signals.jsonl` on hub -> included in `--all`, excluded in `--studio`.
    write_sig(
        &crate::store::hollywood_dir(&scratch.dir),
        backlot_model::hollywood::HOLLYWOOD,
        &format!(
            "{{\"ts_ms\":{},\"event\":\"UserPromptSubmit\"}}\n{{\"ts_ms\":{},\"event\":\"PreToolUse\"}}\n{{\"ts_ms\":{},\"event\":\"Stop\"}}\n{{\"ts_ms\":{},\"event\":\"Stop\"}}\n",
            in_win,
            in_win + 1,
            in_win + 2,
            in_win + 3
        ),
    );

    // 1. Full window on acme-shop: all 110 PreToolUse + 10 beforeShellExecution in t1 (total t1=120; t2=10; t3=30 -> [10, 30, 120] p50=30 p90=102 max=120).
    let full_json: serde_json::Value =
        serde_json::from_str(&ok(&env, "metrics --studio acme-shop --json")).unwrap();
    let full_calls = &full_json["studios"][0]["calls"];
    assert_eq!(full_calls["build_actor"]["tool_calls"], 160);
    assert_eq!(full_calls["build_actor"]["turns"], 5);
    assert_eq!(full_calls["audit_actor"]["tool_calls"], 2);
    assert_eq!(full_calls["audit_actor"]["turns"], 1);
    assert_eq!(full_calls["director"]["tool_calls"], 1);
    assert_eq!(full_calls["director"]["turns"], 1);
    assert_eq!(full_calls["total"]["tool_calls"], 163);
    assert_eq!(full_calls["total"]["turns"], 7);
    assert_eq!(full_calls["build_actor_per_accepted_task"]["samples"], 3);
    assert_eq!(full_calls["build_actor_per_accepted_task"]["p50"], 30);
    assert_eq!(full_calls["build_actor_per_accepted_task"]["p90"], 102);
    assert_eq!(full_calls["build_actor_per_accepted_task"]["max"], 120);
    assert!(full_json["all"]["calls"]["hollywood"].is_null());

    // 2. `--since 1h` excludes the 10 `old_ts` PreToolUse records ([10, 30, 110] -> p50=30 p90=94 max=110).
    let win_json: serde_json::Value =
        serde_json::from_str(&ok(&env, "metrics --studio acme-shop --since 1h --json")).unwrap();
    let win_calls = &win_json["studios"][0]["calls"];
    assert_eq!(win_calls["build_actor"]["tool_calls"], 150);
    assert_eq!(win_calls["build_actor_per_accepted_task"]["p50"], 30);
    assert_eq!(win_calls["build_actor_per_accepted_task"]["p90"], 94);
    assert_eq!(win_calls["build_actor_per_accepted_task"]["max"], 110);

    // 3. Single remote machine studio: null in JSON, n/a in text, never 0.
    let mut no_studio_vars = env.vars.clone();
    no_studio_vars.remove("BACKLOT_STUDIO");
    let no_studio_env = crate::cli::Env {
        vars: no_studio_vars,
    };
    let remote_json: serde_json::Value =
        serde_json::from_str(&ok(&no_studio_env, "metrics --studio remote-box --json")).unwrap();
    assert!(remote_json["studios"][0]["calls"].is_null());
    assert!(remote_json["all"]["calls"].is_null());
    let remote_text = ok(&no_studio_env, "metrics --studio remote-box");
    let calls_section = remote_text
        .split("calls (tool/turns")
        .nth(1)
        .expect("calls section present");
    assert!(calls_section.contains("n/a"), "{calls_section}");
    assert!(
        !calls_section
            .lines()
            .any(|l| l.starts_with("remote-box") && l.contains('0')),
        "remote studio must never show 0 calls: {calls_section}"
    );

    // 4. `--all` includes Hollywood's signals.jsonl and fits <= 100 columns.
    let all_json: serde_json::Value =
        serde_json::from_str(&ok(&env, "metrics --all --json")).unwrap();
    assert_eq!(all_json["all"]["calls"]["studios_available"], 1);
    assert_eq!(all_json["all"]["calls"]["studios_unavailable"], 1);
    assert_eq!(all_json["all"]["calls"]["hollywood"]["tool_calls"], 1);
    assert_eq!(all_json["all"]["calls"]["hollywood"]["turns"], 1);
    let all_text = ok(&env, "metrics --all");
    assert!(all_text.contains("hollywood (all): 1/1"), "{all_text}");
    for line in all_text.lines() {
        assert!(
            line.chars().count() <= 100,
            "line > 100 chars ({}): {line}",
            line.chars().count()
        );
    }
}
