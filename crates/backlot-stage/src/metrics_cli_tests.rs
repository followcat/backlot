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
        follow_ups: vec![],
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
                follow_up_for: None,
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
                follow_up_for: None,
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
    assert_eq!(v["schema_version"], 2);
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

#[test]
fn metrics_streams_wakes_and_accepted_economy_end_to_end() {
    use backlot_model::event::ActorIdentity;

    let (scratch, mut env) = scratch();
    let now = now_ms();
    let old_ts = now - 2 * 3_600_000;
    let in_win = now - 600_000;

    let mut studio_created = studio_ev(1, old_ts, "Acme", "/home/user/acme", Vec::new());
    if let EventKind::StudioCreated { roles, .. } = &mut studio_created.kind {
        roles.producer = ActorIdentity {
            runner: "agy".into(),
            runner_version: None,
            model: "unpriced-m".into(),
            effort: None,
            permission_profile: "standard".into(),
        };
    }

    let role_start_ev = |seq: u64, ts: u64, role: &str, runner: &str, model: &str, sid: &str| {
        evt(
            seq,
            ts,
            "stage",
            EventKind::RoleStarted {
                role: role.into(),
                terminal: None,
                actor: Some(ActorIdentity {
                    runner: runner.into(),
                    runner_version: None,
                    model: model.into(),
                    effort: None,
                    permission_profile: "standard".into(),
                }),
                session_id: Some(sid.into()),
                reason: None,
                prompt_hash: None,
                prompt_bytes: None,
                compact_tokens: None,
            },
        )
    };

    let events = vec![
        studio_created,
        evt(2, old_ts + 50, "director", task_created("t1", "feature", 1)),
        evt(3, old_ts + 100, "director", cast("t1", "actor-a", "a")),
        role_start_ev(4, old_ts + 150, "actor-t1-c1", "cmd", "priced-m", "s-a1"),
        role_start_ev(5, in_win + 50, "director", "cmd", "priced-m", "s-dir"),
        role_start_ev(6, in_win + 60, "producer", "agy", "unpriced-m", "s-prod"),
        evt(7, in_win + 100, "actor", delivered("t1", 1, "a", 1)),
        evt(
            8,
            in_win + 120,
            "stage",
            EventKind::MessageQueued {
                to: "director".into(),
                file: Some("t1-d1.md".into()),
                purpose: Some("review".into()),
                source_seq: Some(7),
                about: None,
                for_role: None,
                prompt: None,
            },
        ),
        evt(
            9,
            in_win + 130,
            "stage",
            EventKind::MessageDelivered { target: 8 },
        ),
        evt(
            10,
            in_win + 200,
            "director",
            reviewed("t1", 1, Verdict::Accepted, Vec::new()),
        ),
    ];
    let acme_dir = crate::store::studio_dir(&scratch.dir, "acme-shop");
    write_events(&acme_dir, &events, None);

    let write_role_file = |role: &str, file: &str, body: &str| {
        let path = acme_dir.join("roles").join(role).join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    };

    // actor-t1-c1 has pre-window signals & usage (included in accepted_tasks lifecycle)
    // plus in-window signals & legacy usage (omitting llm_calls).
    write_role_file(
        "actor-t1-c1",
        "signals.jsonl",
        &format!(
            concat!(
                "{{\"ts_ms\":{t1},\"event\":\"UserPromptSubmit\"}}\n",
                "{{\"ts_ms\":{t2},\"event\":\"UserPromptSubmit\",\"invocation\":1}}\n",
                "{{\"ts_ms\":{t3},\"event\":\"PreToolUse\",\"is_status\":true}}\n",
                "{{\"ts_ms\":{t4},\"event\":\"PreToolUse\"}}\n",
                "{{\"ts_ms\":{t5},\"event\":\"UserPromptSubmit\",\"invocation\":2}}\n",
                "{{\"ts_ms\":{t6},\"event\":\"PreToolUse\"}}\n"
            ),
            t1 = old_ts + 160,
            t2 = old_ts + 170,
            t3 = old_ts + 180,
            t4 = old_ts + 190,
            t5 = in_win + 80,
            t6 = in_win + 90,
        ),
    );
    write_role_file(
        "actor-t1-c1",
        "usage.jsonl",
        &format!(
            concat!(
                "{{\"ts_ms\":{u1},\"session\":\"s-a1\",\"model\":\"priced-m\",\"input_tokens\":1000,\"output_tokens\":200,\"llm_calls\":4}}\n",
                "{{\"ts_ms\":{u2},\"session\":\"s-a1\",\"model\":\"priced-m\",\"input_tokens\":500,\"output_tokens\":100}}\n"
            ),
            u1 = old_ts + 200,
            u2 = in_win + 95,
        ),
    );
    write_role_file(
        "director",
        "signals.jsonl",
        &format!(
            "{{\"ts_ms\":{},\"event\":\"PreToolUse\",\"is_status\":true}}\n",
            in_win + 140
        ),
    );
    write_role_file(
        "director",
        "usage.jsonl",
        &format!(
            "{{\"ts_ms\":{},\"session\":\"s-dir\",\"model\":\"priced-m\",\"input_tokens\":200,\"output_tokens\":50,\"llm_calls\":1}}\n",
            in_win + 150
        ),
    );
    // Producer uses unpriced model -> cost_micros_usd must stay null / '-' cleanly.
    write_role_file(
        "producer",
        "usage.jsonl",
        &format!(
            "{{\"ts_ms\":{},\"session\":\"s-prod\",\"model\":\"unpriced-m\",\"input_tokens\":300,\"output_tokens\":40,\"llm_calls\":2}}\n",
            in_win + 70
        ),
    );

    // Remote studio alongside local studio.
    let mut remote_created = studio_ev(1, in_win, "Remote", "/home/user/remote", Vec::new());
    if let EventKind::StudioCreated { machine, .. } = &mut remote_created.kind {
        *machine = Some("host-b".into());
    }
    write_events(
        &crate::store::studio_dir(&scratch.dir, "remote-box"),
        &[remote_created],
        None,
    );

    let cfg_home = scratch.files.join("cfg");
    fs::create_dir_all(cfg_home.join("backlot")).unwrap();
    fs::write(
        cfg_home.join("backlot/config.toml"),
        "[prices.\"cmd/priced-m\"]\ninput = 2\noutput = 4\n",
    )
    .unwrap();
    env.vars.insert(
        "XDG_CONFIG_HOME".into(),
        cfg_home.to_string_lossy().into_owned(),
    );

    // 1. Full window JSON: v1 keys + wakes + accepted_tasks + remote nulls.
    let all_json: serde_json::Value =
        serde_json::from_str(&ok(&env, "metrics --all --json")).unwrap();
    assert_eq!(all_json["schema_version"], 2);
    assert!(all_json["all"]["calls"].is_object());
    assert!(all_json["all"]["tokens"].is_object());
    assert!(all_json["all"]["quality"].is_object());

    let acme_wakes = &all_json["studios"][0]["wakes"];
    assert_eq!(
        acme_wakes["by_reason"]["dispatch_build"]["status_tool_calls"],
        1
    );
    assert_eq!(acme_wakes["by_reason"]["dispatch_build"]["tool_calls"], 3);
    assert_eq!(acme_wakes["by_reason"]["dispatch_build"]["llm_calls"], 3);
    assert_eq!(acme_wakes["by_reason"]["role_start"]["llm_calls"], 2);
    assert_eq!(acme_wakes["by_reason"]["review_d1"]["status_tool_calls"], 1);
    assert_eq!(acme_wakes["by_reason"]["role_start"]["unpriced_records"], 1);
    assert!(acme_wakes["by_reason"]["role_start"]["cost_micros_usd"].is_null());

    let eco = &all_json["all"]["accepted_tasks"];
    assert_eq!(eco["samples"], 1);
    assert_eq!(eco["deliveries_mean"], 1.0);
    assert_eq!(eco["build"]["total_tokens"]["p50"], 1800);
    assert_eq!(eco["build"]["tool_calls"]["p50"], 3);
    assert_eq!(eco["director_review"]["total_tokens"]["p50"], 250);

    // Remote studio must report null for wakes & accepted_tasks.
    let remote_studio = all_json["studios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["studio"] == "remote-box")
        .unwrap();
    assert!(remote_studio["wakes"].is_null());
    assert!(remote_studio["accepted_tasks"].is_null());

    // 2. `--since 1h` narrows calls/tokens, while accepted_tasks keeps pre-window usage (1800).
    let win_json: serde_json::Value =
        serde_json::from_str(&ok(&env, "metrics --studio acme-shop --since 1h --json")).unwrap();
    assert_eq!(
        win_json["studios"][0]["tokens"]["total"]["input_tokens"],
        1000
    );
    assert_eq!(win_json["studios"][0]["calls"]["total"]["tool_calls"], 2);
    assert_eq!(win_json["studios"][0]["calls"]["total"]["turns"], 0);
    assert_eq!(
        win_json["all"]["accepted_tasks"]["build"]["total_tokens"]["p50"],
        1800
    );

    // 3. Text output contains both economy tables, remote note, and <=100 cols.
    let all_text = ok(&env, "metrics --all");
    assert!(
        all_text.contains("wakes by reason (cost covers priced records only):"),
        "{all_text}"
    );
    assert!(
        all_text.contains("accepted task economy (build + review + audit):"),
        "{all_text}"
    );
    assert!(all_text.contains("role_start"), "{all_text}");
    assert!(all_text.contains("director_review"), "{all_text}");
    assert!(
        all_text.contains("note: remote studio wake/economy logs unavailable on hub"),
        "{all_text}"
    );
    let role_start_line = all_text
        .lines()
        .find(|l| l.starts_with("role_start "))
        .expect("role_start row");
    assert!(role_start_line.contains(" - "), "{role_start_line}");
    assert!(!role_start_line.contains("$0"), "{role_start_line}");
    let expected_economy = concat!(
        "wakes by reason (cost covers priced records only):\n",
        "reason               wakes     llm    tool   stat   coal     ctx      cost    unp\n",
        "dispatch_build           1       3       3      1      0     500   $0.0042      0\n",
        "review_d1                1       1       1      1      0     200   $0.0006      0\n",
        "role_start               2       2       0      0      0     150         -      1\n",
        "total                    4       6       4      2      0     333   $0.0048      1\n",
        "\n",
        "accepted task economy (build + review + audit):\n",
        "samples: 1, deliveries_mean: 1.00\n",
        "stage             llm(p50/p90)  tool(p50/p90)  tok(p50/p90)    cost(p50/p90)  cost-tot\n",
        "total                      4/4            4/4     2.0k/2.0k  $0.0048/$0.0048   $0.0048\n",
        "build                      3/3            3/3     1.8k/1.8k  $0.0042/$0.0042   $0.0042\n",
        "director_review            1/1            1/1       250/250  $0.0006/$0.0006   $0.0006\n",
        "supervision_audit            -            0/0           0/0                -         -\n",
        "verdict_overhead             -            0/0           0/0                -         -\n",
        "note: remote studio wake/economy logs unavailable on hub\n",
    );
    assert!(
        all_text.contains(expected_economy),
        "economy output mismatch:\n{all_text}"
    );
    for line in all_text.lines() {
        assert!(
            line.chars().count() <= 100,
            "line > 100 chars ({}): {line}",
            line.chars().count()
        );
    }

    let mut no_studio_vars = env.vars.clone();
    no_studio_vars.remove("BACKLOT_STUDIO");
    let no_studio_env = crate::cli::Env {
        vars: no_studio_vars,
    };
    let remote_text = ok(&no_studio_env, "metrics --studio remote-box");
    let wakes_part = remote_text.split("wakes by reason").nth(1).unwrap();
    assert!(wakes_part.contains("n/a"), "{wakes_part}");
}

#[test]
fn economy_render_handles_billions_tokens_and_five_figure_costs_within_100_cols() {
    use std::collections::BTreeMap;

    use backlot_model::metrics::{
        AcceptedTasksEconomy, AggregateMetrics, EconomyStageSummary, MetricDist, MetricsReport,
        StudioMetrics, StudioWakesMetrics, WakeReason, WakeReasonBucket,
    };

    let big_bucket = WakeReasonBucket {
        wakes: 12_345,
        coalesced_events: 999,
        llm_calls: Some(2_500_000),
        tool_calls: 15_000_000,
        status_tool_calls: 123_456,
        turns: 12_345,
        input_tokens: 45_000_000_000,
        output_tokens: 5_000_000_000,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        mean_context_tokens: Some(45_000_000_000),
        cost_micros_usd: Some(45_678_000_000),
        priced_records: 100,
        unpriced_records: 5,
    };
    let mut by_reason = BTreeMap::new();
    by_reason.insert(WakeReason::SupervisionVerdict, big_bucket.clone());
    by_reason.insert(
        WakeReason::Nudge,
        WakeReasonBucket {
            wakes: 2,
            cost_micros_usd: None,
            llm_calls: None,
            mean_context_tokens: None,
            unpriced_records: 2,
            ..WakeReasonBucket::default()
        },
    );
    let wakes = StudioWakesMetrics {
        by_reason,
        total: big_bucket,
        unattributed_records: 3,
    };
    let big_stage = EconomyStageSummary {
        llm_calls: MetricDist {
            samples: 2,
            p50: Some(1_200_000),
            p90: Some(9_900_000),
            mean: Some(5_550_000.0),
            total: Some(11_100_000),
        },
        tool_calls: MetricDist {
            samples: 2,
            p50: Some(5_000_000),
            p90: Some(12_000_000),
            mean: Some(8_500_000.0),
            total: Some(17_000_000),
        },
        total_tokens: MetricDist {
            samples: 2,
            p50: Some(25_000_000_000),
            p90: Some(95_000_000_000),
            mean: Some(60_000_000_000.0),
            total: Some(120_000_000_000),
        },
        cost_micros_usd: MetricDist {
            samples: 1,
            p50: Some(12_345_000_000),
            p90: Some(54_321_000_000),
            mean: Some(33_333_000_000.0),
            total: Some(66_666_000_000),
        },
    };
    let report = MetricsReport {
        schema_version: 2,
        since_ms: None,
        now_ms: 1_000,
        unknown_events_skipped: 0,
        studios: vec![StudioMetrics {
            studio: "s".into(),
            wakes: None,
            accepted_tasks: None,
            ..StudioMetrics::default()
        }],
        all: AggregateMetrics {
            wakes: Some(wakes),
            accepted_tasks: Some(AcceptedTasksEconomy {
                samples: 2,
                deliveries_mean: Some(1.5),
                accepted_with_follow_ups: 1,
                total: big_stage.clone(),
                build: big_stage,
                director_review: EconomyStageSummary::default(),
                supervision_audit: EconomyStageSummary::default(),
                verdict_overhead: EconomyStageSummary::default(),
            }),
            ..AggregateMetrics::default()
        },
    };

    let out = crate::metrics_render::render_metrics_table(&report, None);
    for line in out.lines() {
        assert!(
            line.chars().count() <= 100,
            "line > 100 chars ({}): {line}",
            line.chars().count()
        );
        assert!(!line.contains('…'), "line truncated unexpectedly: {line}");
    }
    assert!(out.contains("45.0b"), "{out}");
    assert!(out.contains("$45678"), "{out}");
    assert!(out.contains("$12345/$54321"), "{out}");
    assert!(out.contains("$66666"), "{out}");
    assert!(
        out.contains("note: 3 signal/usage record(s) not attributed to a wake"),
        "{out}"
    );
    assert!(out.contains("note: cost covers 1/2 priced tasks"), "{out}");
    assert!(
        out.contains("note: remote studio wake/economy logs unavailable on hub"),
        "{out}"
    );
}
