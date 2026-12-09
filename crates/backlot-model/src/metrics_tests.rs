//! Hand-counted ledger metric tests over synthetic neutral studios.

use crate::attention::AttentionClass;
use crate::event::PERMISSION_PROMPT;
use crate::hollywood::{HollywoodEvent, HollywoodKind};
use crate::metrics::{METRICS_SCHEMA_VERSION, MetricsInput, StudioEventsInput, compute_metrics};
use crate::metrics_test_fx::acme_events;
use crate::testkit::{base_events, nhw};

fn hevt(seq: u64, ts_ms: u64, role: &str, kind: HollywoodKind) -> HollywoodEvent {
    nhw(role, kind).stamp(seq, ts_ms)
}

fn hmsg(
    seq: u64,
    ts_ms: u64,
    role: &str,
    studio: &str,
    file: Option<&str>,
    src: Option<u64>,
) -> HollywoodEvent {
    let kind = HollywoodKind::MessageSent {
        to: "hollywood".into(),
        studio: Some(studio.into()),
        text: file.is_none().then(|| "hi".into()),
        file: file.map(str::to_string),
        source_seq: src,
        about: None,
        purpose: None,
        signal: None,
    };
    hevt(seq, ts_ms, role, kind)
}

fn hollywood_events() -> Vec<HollywoodEvent> {
    vec![
        hmsg(1, 50_000, "stage", "acme-shop", Some("h1.md"), Some(1)),
        hevt(
            2,
            50_500,
            "stage",
            HollywoodKind::MessageDropped {
                target: 1,
                reason: "stale".into(),
            },
        ),
        hmsg(3, 51_000, "stage", "beta-api", Some("h2.md"), Some(2)),
        hevt(
            4,
            51_500,
            "stage",
            HollywoodKind::MessageDelivered { target: 3 },
        ),
        hmsg(5, 52_000, "stage", "beta-api", Some("h3.md"), Some(2)),
        hevt(
            6,
            52_500,
            "stage",
            HollywoodKind::MessageDropped {
                target: 5,
                reason: "stale".into(),
            },
        ),
        hmsg(7, 53_000, "user", "acme-shop", None, None),
    ]
}

#[test]
fn hand_counted_metrics_across_studios() {
    let report = compute_metrics(&MetricsInput {
        studios: vec![
            StudioEventsInput {
                studio: "acme-shop".into(),
                events: acme_events(),
                signals: Some(Vec::new()),
                usage: None,
            },
            StudioEventsInput {
                studio: "beta-api".into(),
                events: base_events(),
                signals: Some(Vec::new()),
                usage: None,
            },
        ],
        hollywood_events: hollywood_events(),
        hollywood_include_unscoped: true,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: None,
        now_ms: 200_000,
    });

    assert_eq!(report.schema_version, METRICS_SCHEMA_VERSION);
    assert_eq!(report.unknown_events_skipped, 1);
    let acme = &report.studios[0];
    assert_eq!(acme.unknown_events, 1);

    assert_eq!(acme.quality.delivered_tasks, 2);
    assert_eq!(acme.quality.first_delivery_accepted, 1);
    assert!((acme.quality.first_delivery_pass_rate.unwrap() - 0.5).abs() < 1e-9);
    assert_eq!(acme.quality.deliveries, 3);
    assert_eq!(acme.quality.changes_requested_reviews, 1);
    assert!((acme.quality.changes_requested_rate.unwrap() - (1.0 / 3.0)).abs() < 1e-9);
    assert_eq!(acme.quality.created_tasks, 2);
    assert_eq!(acme.quality.early_tasks, 1);

    assert!(acme.checks.configured);
    assert_eq!(acme.checks.configured_checks, 2);
    assert_eq!(acme.checks.task_checked, 2);
    assert_eq!(acme.checks.task_checked_passed, 1);
    assert_eq!(acme.checks.task_checked_failed, 1);
    assert_eq!(acme.findings.task_finding_events, 1);
    assert_eq!(acme.findings.findings, 2);

    assert_eq!(acme.continuity.director_actor_tells, 2);
    assert!((acme.continuity.tells_per_task.unwrap() - 1.0).abs() < 1e-9);

    let pp_is_stuck = AttentionClass::of(PERMISSION_PROMPT, false) == AttentionClass::Stuck;
    assert_eq!(acme.attention.total, 8);
    assert_eq!(acme.attention.open, 1);
    assert_eq!(
        acme.attention.by_class.needs_you.count,
        if pp_is_stuck { 1 } else { 2 }
    );
    assert_eq!(
        acme.attention.by_class.needs_you.open_ms,
        if pp_is_stuck { 2_000 } else { 3_500 }
    );
    assert_eq!(
        acme.attention.by_class.stuck.count,
        if pp_is_stuck { 6 } else { 5 }
    );
    assert_eq!(
        acme.attention.by_class.stuck.open_ms,
        if pp_is_stuck { 9_500 } else { 8_000 }
    );
    assert_eq!(acme.attention.by_class.info.count, 1);
    assert_eq!(acme.attention.by_class.info.open, 1);
    assert_eq!(acme.attention.by_class.info.open_ms, 130_000);
    assert_eq!(acme.attention.permission_prompts_not_needs_user.count, 1);
    assert_eq!(
        acme.attention.permission_prompts_not_needs_user.open_ms,
        1_500
    );
    assert_eq!(acme.attention.rate_limited.total, 4);
    assert_eq!(acme.attention.rate_limited.windows, 2);
    assert_eq!(acme.attention.rate_limited.max_per_window, 3);
    assert!((acme.attention.rate_limited.avg_per_window.unwrap() - 2.0).abs() < 1e-9);

    assert_eq!(acme.approvals.total, 3);
    assert_eq!(acme.approvals.allow, 2);
    assert_eq!(acme.approvals.deny, 1);
    assert_eq!(acme.refused.total, 4);
    assert_eq!(acme.refused.without_probes, 2);
    assert_eq!(acme.refused.probes_dropped_by_209, 2);
    assert_eq!(acme.refused.by_rule["probe-rule"].without_probes, 0);
    assert_eq!(acme.refused.by_rule["danger-rm"].without_probes, 1);

    assert_eq!(acme.hollywood.notices_sent, 1);
    assert_eq!(acme.hollywood.notices_dropped, 1);
    assert!((acme.hollywood.drop_rate.unwrap() - 1.0).abs() < 1e-9);

    assert_eq!(acme.timing.opening_ms, Some(3_000));
    assert_eq!(acme.timing.review_latency_samples, 3);
    assert_eq!(acme.timing.review_latency_p50_ms, Some(3_000));
    assert_eq!(acme.timing.review_latency_p90_ms, Some(8_600));
    assert_eq!(acme.timing.task_wall_clock_samples, 2);
    assert_eq!(acme.timing.task_wall_clock_p50_ms, Some(31_000));
    assert_eq!(acme.timing.pause_clusters, 1);
    assert_eq!(acme.timing.paused_tasks_in_clusters, 3);

    assert_eq!(report.all.studios_total, 2);
    assert_eq!(report.all.studios_with_checks, 1);
    assert!((report.all.checks_coverage_rate.unwrap() - 0.5).abs() < 1e-9);
    assert_eq!(report.all.hollywood.notices_sent, 3);
    assert_eq!(report.all.hollywood.notices_dropped, 2);
}

#[test]
fn since_window_excludes_older_events_and_caps_open_time() {
    let report = compute_metrics(&MetricsInput {
        studios: vec![StudioEventsInput {
            studio: "acme-shop".into(),
            events: acme_events(),
            signals: Some(Vec::new()),
            usage: None,
        }],
        hollywood_events: hollywood_events(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: Some(50_000),
        now_ms: 200_000,
    });
    let acme = &report.studios[0];
    assert_eq!(acme.quality.deliveries, 0);
    assert_eq!(acme.quality.created_tasks, 0);
    assert_eq!(acme.timing.opening_ms, None);
    assert_eq!(acme.timing.review_latency_samples, 1);
    assert_eq!(acme.attention.total, 8);
    assert_eq!(acme.hollywood.notices_sent, 1);
}

#[test]
fn metrics_json_shape_contains_expected_keys() {
    let report = compute_metrics(&MetricsInput {
        studios: vec![StudioEventsInput {
            studio: "acme-shop".into(),
            events: acme_events(),
            signals: Some(Vec::new()),
            usage: None,
        }],
        hollywood_events: hollywood_events(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: None,
        now_ms: 200_000,
    });
    let val = serde_json::to_value(&report).expect("serialize metrics report");
    assert_eq!(val["schema_version"], 2);
    assert!(val["studios"].is_array());
    assert!(val["all"].is_object());
    assert!(val["all"]["quality"]["first_delivery_pass_rate"].is_number());
    assert!(val["all"]["attention"]["by_class"]["needs_you"].is_object());
    assert!(val["all"]["attention"]["rate_limited"]["windows"].is_number());
    assert!(val["all"]["refused"]["without_probes"].is_number());
    assert!(val["all"]["hollywood"]["drop_rate"].is_number());
    assert!(val["all"]["timing"]["pause_clusters"].is_number());
    assert!(val["all"]["calls"]["studios_available"].is_number());
}

#[test]
fn calls_classification_buckets_percentiles_and_remote_handling() {
    use crate::event::{EventKind, Verdict};
    use crate::metrics::{
        BuildActorTaskCalls, CallTurnCounts, RoleSignalCounts, SignalKind, classify_signal_line,
    };
    use crate::testkit::{actor, cast, delivered, ev, reviewed, task_created};

    // Signal line classification: PreToolUse, cursor beforeShellExecution, UserPromptSubmit;
    // ignore Stop (double Stop from agy), PermitAutoAllow, blank lines, and old timestamps.
    let lines = [
        r#"{"ts_ms":1000,"event":"UserPromptSubmit"}"#,
        r#"{"ts_ms":2000,"event":"PreToolUse","tool_name":"bash"}"#,
        r#"{"ts_ms":2500,"event":"beforeShellExecution","command":"ls"}"#,
        r#"{"ts_ms":2600,"event":"PermitAutoAllow","command":"ls","decision":"allow"}"#,
        r#"{"ts_ms":2700,"event":"Stop"}"#,
        r#"{"ts_ms":2701,"event":"Stop"}"#,
        r#"{"ts_ms":2800,"event":"PostToolUse"}"#,
        // agy: one turn of three model calls, then the next message.
        r#"{"ts_ms":2900,"event":"UserPromptSubmit","invocation":0}"#,
        r#"{"ts_ms":2901,"event":"UserPromptSubmit","invocation":1}"#,
        r#"{"ts_ms":2902,"event":"UserPromptSubmit","invocation":2}"#,
        r#"{"ts_ms":2950,"event":"UserPromptSubmit","invocation":0}"#,
        "",
        "{corrupt trailing line",
    ];
    let mut calls = 0usize;
    let mut turns = 0usize;
    for l in lines {
        match classify_signal_line(l, None) {
            Some(SignalKind::ToolCall) => calls += 1,
            Some(SignalKind::Turn) => turns += 1,
            Some(SignalKind::LlmStep) | None => {}
        }
    }
    assert_eq!(calls, 2);
    assert_eq!(turns, 3);
    assert_eq!(classify_signal_line(lines[0], Some(1500)), None);
    assert_eq!(
        classify_signal_line(lines[1], Some(2000)),
        Some(SignalKind::ToolCall)
    );

    // Hub studio with multi-cast build tasks, audit task, open task, and fixed roles.
    let mut events = base_events();
    let audit_task = task_created("t-audit", "audit", 1);
    let accept =
        |events: &mut Vec<crate::event::Event>, seq: u64, ts_ms: u64, task: &str, d: u32| {
            let mut e = ev(seq, "actor", delivered(task, d, "a", 1));
            e.ts_ms = ts_ms;
            events.push(e);
            let mut r = ev(
                seq + 1,
                "director",
                reviewed(task, d, Verdict::Accepted, Vec::new()),
            );
            r.ts_ms = ts_ms + 1_000;
            events.push(r);
        };
    let cast_ts = |seq: u64, ts_ms: u64, kind: EventKind| {
        let mut e = ev(seq, "director", kind);
        e.ts_ms = ts_ms;
        e
    };
    events.push(cast_ts(4, 10_000, cast("t1", "actor-a", "a")));
    events.push(cast_ts(
        5,
        11_000,
        EventKind::RoleRecast {
            role: "actor-t1-c1".into(),
            actor: actor("b"),
            reason: Some("compacted".into()),
            card: None,
        },
    ));
    accept(&mut events, 6, 12_000, "t1", 1); // accepted build task t1 @ 13_000ms
    events.push(cast_ts(8, 20_000, task_created("t2", "feature", 1)));
    events.push(cast_ts(9, 21_000, cast("t2", "actor-a", "a")));
    accept(&mut events, 10, 22_000, "t2", 1); // accepted build task t2 @ 23_000ms
    events.push(cast_ts(12, 30_000, task_created("t3", "feature", 1)));
    events.push(cast_ts(13, 31_000, cast("t3", "actor-a", "a")));
    accept(&mut events, 14, 32_000, "t3", 1); // accepted build task t3 @ 33_000ms
    events.push(cast_ts(16, 40_000, audit_task));
    events.push(cast_ts(17, 41_000, cast("t-audit", "actor-a", "a")));
    accept(&mut events, 18, 42_000, "t-audit", 1); // audit task @ 43_000ms
    events.push(cast_ts(20, 50_000, task_created("t-open", "feature", 1)));
    events.push(cast_ts(21, 51_000, cast("t-open", "actor-a", "a")));

    // Per-cast signal counts:
    // t1: c1(10) + c2(20) = 30 tool calls; t2: 10; t3: 100 -> sorted [10, 30, 100]
    // p50 = 30, p90 = round(30 + 0.8*(100-30)) = 86, max = 100.
    // t-open (999) is in build_actor bucket, NOT in accepted-task distribution.
    // t-audit (7/2) is in audit_actor bucket, NOT build_actor.
    let signals = vec![
        RoleSignalCounts {
            role: "actor-t1-c1".into(),
            tool_calls: 10,
            turns: 2,
            activity: 1,
        },
        RoleSignalCounts {
            role: "actor-t1-c2".into(),
            tool_calls: 20,
            turns: 3,
            activity: 1,
        },
        RoleSignalCounts {
            role: "actor-t2-c1".into(),
            tool_calls: 10,
            turns: 1,
            activity: 1,
        },
        RoleSignalCounts {
            role: "actor-t3-c1".into(),
            tool_calls: 100,
            turns: 5,
            activity: 1,
        },
        RoleSignalCounts {
            role: "actor-t-open-c1".into(),
            tool_calls: 999,
            turns: 9,
            activity: 1,
        },
        RoleSignalCounts {
            role: "actor-t-audit-c1".into(),
            tool_calls: 7,
            turns: 2,
            activity: 1,
        },
        RoleSignalCounts {
            role: "producer".into(),
            tool_calls: 4,
            turns: 2,
            activity: 1,
        },
        RoleSignalCounts {
            role: "director".into(),
            tool_calls: 6,
            turns: 3,
            activity: 1,
        },
        RoleSignalCounts {
            role: "writer".into(),
            tool_calls: 8,
            turns: 4,
            activity: 1,
        },
        RoleSignalCounts {
            role: "supervisor".into(),
            tool_calls: 2,
            turns: 1,
            activity: 1,
        },
    ];

    let report = compute_metrics(&MetricsInput {
        studios: vec![
            StudioEventsInput {
                studio: "hub-a".into(),
                events: events.clone(),
                signals: Some(signals),
                usage: None,
            },
            StudioEventsInput {
                studio: "remote-b".into(),
                events,
                signals: None,
                usage: None,
            },
        ],
        hollywood_events: hollywood_events(),
        hollywood_include_unscoped: true,
        hollywood_signals: Some(CallTurnCounts {
            tool_calls: 15,
            turns: 4,
        }),
        prices: Default::default(),
        since_ms: None,
        now_ms: 100_000,
    });

    let hub = report
        .studios
        .iter()
        .find(|s| s.studio == "hub-a")
        .unwrap()
        .calls
        .as_ref()
        .unwrap();
    assert_eq!(
        hub.build_actor,
        CallTurnCounts {
            tool_calls: 1139,
            turns: 20
        }
    );
    assert_eq!(
        hub.audit_actor,
        CallTurnCounts {
            tool_calls: 7,
            turns: 2
        }
    );
    assert_eq!(
        hub.producer,
        CallTurnCounts {
            tool_calls: 4,
            turns: 2
        }
    );
    assert_eq!(
        hub.director,
        CallTurnCounts {
            tool_calls: 6,
            turns: 3
        }
    );
    assert_eq!(
        hub.writer,
        CallTurnCounts {
            tool_calls: 8,
            turns: 4
        }
    );
    assert_eq!(
        hub.supervisor,
        CallTurnCounts {
            tool_calls: 2,
            turns: 1
        }
    );
    assert_eq!(
        hub.total,
        CallTurnCounts {
            tool_calls: 1166,
            turns: 32
        }
    );
    assert_eq!(
        hub.build_actor_per_accepted_task,
        BuildActorTaskCalls {
            samples: 3,
            p50: Some(30),
            p90: Some(86),
            max: Some(100),
        }
    );

    let remote = report
        .studios
        .iter()
        .find(|s| s.studio == "remote-b")
        .unwrap();
    assert!(remote.calls.is_none());

    let all_calls = report.all.calls.as_ref().unwrap();
    assert_eq!(all_calls.studios_available, 1);
    assert_eq!(all_calls.studios_unavailable, 1);
    assert_eq!(all_calls.total, Some(hub.total));
    assert_eq!(
        all_calls.hollywood,
        Some(CallTurnCounts {
            tool_calls: 15,
            turns: 4
        })
    );
    assert_eq!(
        all_calls.build_actor_per_accepted_task,
        Some(hub.build_actor_per_accepted_task)
    );

    // Remote-only studio without `--all` reports `calls: None` at both studio and `all`.
    let remote_only = compute_metrics(&MetricsInput {
        studios: vec![StudioEventsInput {
            studio: "remote-b".into(),
            events: base_events(),
            signals: None,
            usage: None,
        }],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices: Default::default(),
        since_ms: None,
        now_ms: 100_000,
    });
    assert!(remote_only.studios[0].calls.is_none());
    assert!(remote_only.all.calls.is_none());
}
