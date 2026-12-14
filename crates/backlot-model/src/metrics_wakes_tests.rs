use std::collections::BTreeMap;

use crate::event::{
    ActorIdentity, ApprovalDecision, AuditVerdict, Event, EventBy, EventKind, LEDGER_VERSION,
    PERMISSION_PROMPT, PromptAdvice, Verdict,
};
use crate::metrics::{
    METRICS_SCHEMA_VERSION, MetricsInput, RoleSignalSample, RoleUsageLine, SignalKind,
    SignalSampleKind, StudioEventsInput, TokenPrice, WakeReason, classify_signal_line,
    compute_metrics_with_decisions, compute_metrics_with_signals, parse_signal_sample,
};
use crate::testkit::{
    cast, delivered, reviewed, reviewed_supervised, studio_kind, studio_on_machine, task_created,
};

type Sigs = BTreeMap<String, BTreeMap<String, Vec<RoleSignalSample>>>;

fn e(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: LEDGER_VERSION,
        seq,
        ts_ms,
        by: EventBy::role(role),
        kind,
    }
}
fn st(seq: u64, ts: u64, role: &str, run: &str, modl: &str) -> Event {
    let a = Some(ActorIdentity {
        runner: run.into(),
        runner_version: None,
        model: modl.into(),
        effort: None,
        permission_profile: "standard".into(),
    });
    e(
        seq,
        ts,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: None,
            actor: a,
            session_id: Some(role.into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}
fn qm(
    seq: u64,
    ts: u64,
    from: &str,
    to: &str,
    f: Option<&str>,
    pur: Option<&str>,
    src: Option<u64>,
) -> Event {
    e(
        seq,
        ts,
        from,
        EventKind::MessageQueued {
            to: to.into(),
            file: f.map(str::to_string),
            purpose: pur.map(str::to_string),
            source_seq: src,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}
fn qp(seq: u64, ts: u64, to: &str, p: PromptAdvice) -> Event {
    e(
        seq,
        ts,
        "stage",
        EventKind::MessageQueued {
            to: to.into(),
            file: Some("pm.md".into()),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: Some(p),
        },
    )
}
fn q(seq: u64, ts: u64, from: &str, to: &str, f: &str, pur: Option<&str>) -> Event {
    qm(seq, ts, from, to, Some(f), pur, None)
}
fn qs(seq: u64, ts: u64, to: &str, src: u64) -> Event {
    qm(seq, ts, "stage", to, Some("m.md"), None, Some(src))
}
fn md(seq: u64, ts: u64, target: u64) -> Event {
    e(seq, ts, "stage", EventKind::MessageDelivered { target })
}
fn at(seq: u64, ts: u64, role: &str, rsn: &str) -> Event {
    e(
        seq,
        ts,
        "stage",
        EventKind::AttentionRaised {
            role: role.into(),
            reason: rsn.into(),
            detail: "d".into(),
            needs_user: false,
            reset_at_ms: None,
            account: None,
        },
    )
}
fn dlv(seq: u64, ts: u64, t: &str, d: u32) -> Event {
    e(seq, ts, &format!("actor-{t}-c1"), delivered(t, d, "a", 1))
}
fn rvw(seq: u64, ts: u64, t: &str, d: u32, v: Verdict, sup: bool) -> Event {
    e(
        seq,
        ts,
        "director",
        if sup {
            reviewed_supervised(t, d, v, vec![])
        } else {
            reviewed(t, d, v, vec![])
        },
    )
}
fn t_aud(seq: u64, ts: u64, t: &str) -> Event {
    e(
        seq,
        ts,
        "stage",
        EventKind::TaskCreated {
            task: t.into(),
            title: "audit".into(),
            task_kind: "audit".into(),
            requirement_version: 1,
            acceptance: "p.md".into(),
            dependencies: vec![],
            follow_up_for: None,
        },
    )
}
fn svs(seq: u64, ts: u64, t: &str, d: u32, aud: &str, r: u64) -> Event {
    e(
        seq,
        ts,
        "stage",
        EventKind::SupervisionStarted {
            task: t.into(),
            delivery: d,
            audit_task: aud.into(),
            review_seq: r,
        },
    )
}
fn sv(seq: u64, ts: u64, t: &str) -> Event {
    e(
        seq,
        ts,
        &format!("actor-{t}-c1"),
        EventKind::SupervisionVerdict {
            task: t.into(),
            verdict: AuditVerdict::Pass,
            report: "r.md".into(),
            findings: vec![],
            follow_ups: Vec::new(),
            usage: None,
        },
    )
}
fn price(input: f64, output: f64) -> TokenPrice {
    TokenPrice {
        input,
        output,
        cache_read: Some(0.5),
        cache_write: Some(0.5),
    }
}
fn ul(r: &str, ts: u64, m: &str, i: u64, o: u64, c: (u64, u64), l: Option<u64>) -> RoleUsageLine {
    RoleUsageLine {
        role: r.into(),
        ts_ms: ts,
        session: r.into(),
        model: m.into(),
        input_tokens: i,
        output_tokens: o,
        cache_read_tokens: Some(c.0),
        cache_write_tokens: Some(c.1),
        llm_calls: l,
    }
}
fn tu(ts_ms: u64) -> RoleSignalSample {
    RoleSignalSample {
        ts_ms,
        kind: SignalSampleKind::Turn,
    }
}
fn lc(ts_ms: u64) -> RoleSignalSample {
    RoleSignalSample {
        ts_ms,
        kind: SignalSampleKind::LlmCall,
    }
}
fn tc(ts_ms: u64, is_status: bool) -> RoleSignalSample {
    RoleSignalSample {
        ts_ms,
        kind: SignalSampleKind::ToolCall { is_status },
    }
}
fn stu(
    s: &str,
    events: Vec<Event>,
    sig: bool,
    usage: Option<Vec<RoleUsageLine>>,
) -> StudioEventsInput {
    StudioEventsInput {
        studio: s.into(),
        events,
        signals: sig.then(Vec::new),
        usage,
    }
}
type StudioSigs<'a> = (&'a str, Vec<(&'a str, Vec<RoleSignalSample>)>);
fn sm(rows: Vec<StudioSigs<'_>>) -> Sigs {
    rows.into_iter()
        .map(|(s, r)| {
            (
                s.into(),
                r.into_iter().map(|(k, v)| (k.into(), v)).collect(),
            )
        })
        .collect()
}
fn run_w(
    studios: Vec<StudioEventsInput>,
    sigs: Sigs,
    prices: BTreeMap<String, TokenPrice>,
    since_ms: Option<u64>,
) -> crate::metrics::MetricsReport {
    compute_metrics_with_signals(
        &MetricsInput {
            studios,
            hollywood_events: vec![],
            hollywood_include_unscoped: false,
            hollywood_signals: None,
            prices,
            since_ms,
            now_ms: 100_000,
        },
        &BTreeMap::new(),
        &sigs,
    )
}

#[test]
fn classify_signal_line_reports_llm_step_for_nonzero_invocation() {
    assert_eq!(
        classify_signal_line(
            r#"{"ts_ms":2901,"event":"UserPromptSubmit","invocation":1}"#,
            None
        ),
        Some(SignalKind::LlmStep)
    );
}

#[test]
fn parse_signal_sample_covers_tool_turn_llm_step_windows_and_bad_lines() {
    let pre = r#"{"ts_ms":100,"event":"PreToolUse"}"#;
    let pre_s = r#"{"ts_ms":200,"event":"PreToolUse","is_status":true}"#;
    let sh_s = r#"{"ts_ms":300,"event":"beforeShellExecution","is_status":true}"#;
    let t_none = r#"{"ts_ms":400,"event":"UserPromptSubmit"}"#;
    let t_zero = r#"{"ts_ms":500,"event":"UserPromptSubmit","invocation":0}"#;
    let llm2 = r#"{"ts_ms":600,"event":"UserPromptSubmit","invocation":2}"#;
    assert_eq!(parse_signal_sample(pre, None), Some(tc(100, false)));
    assert_eq!(parse_signal_sample(pre_s, None), Some(tc(200, true)));
    assert_eq!(parse_signal_sample(sh_s, None), Some(tc(300, true)));
    assert_eq!(parse_signal_sample(t_none, None), Some(tu(400)));
    assert_eq!(parse_signal_sample(t_zero, None), Some(tu(500)));
    assert_eq!(parse_signal_sample(llm2, None), Some(lc(600)));
    for bad in [
        r#"{"ts_ms":7,"event":"Stop"}"#,
        r#"{"ts_ms":7,"event":"PermitAutoAllow"}"#,
        r#"{"ts_ms":7,"event":"PostToolUse"}"#,
        "",
        "bad",
    ] {
        assert_eq!(
            (
                classify_signal_line(bad, None),
                parse_signal_sample(bad, None)
            ),
            (None, None)
        );
    }
    assert_eq!(parse_signal_sample(t_none, Some(401)), None);
    assert_eq!(parse_signal_sample(t_none, Some(400)), Some(tu(400)));
}

#[test]
fn wake_timeline_classifies_all_reasons_and_attention_rules() {
    use WakeReason::*;
    let prm = PromptAdvice {
        role: "actor-t1-c1".into(),
        attention: 20,
        advise: ApprovalDecision::Allow,
        why: "ok".into(),
    };
    let rsm = EventKind::RoleResumed {
        role: "producer".into(),
        terminal: None,
        actor: None,
        session_id: None,
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
        conversation_db_bytes: None,
    };
    let events = vec![
        e(1, 1_000, "user", studio_kind()),
        e(2, 1_100, "director", task_created("t1", "code", 1)),
        t_aud(3, 1_200, "t2"),
        e(4, 1_300, "director", cast("t1", "actor-a", "a")),
        dlv(5, 1_400, "t1", 1),
        rvw(6, 1_500, "t1", 1, Verdict::ChangesRequested, true),
        dlv(7, 1_600, "t1", 2),
        sv(8, 1_700, "t2"),
        st(9, 2_000, "director", "agy", "m"),
        e(10, 2_100, "stage", rsm),
        st(11, 2_200, "actor-t1-c1", "agy", "m"),
        st(12, 2_300, "actor-t2-c1", "agy", "m"),
        q(
            13,
            3_000,
            "director",
            "actor-t1-c1",
            "d.md",
            Some("dispatch"),
        ),
        md(14, 3_100, 13),
        q(15, 3_200, "stage", "actor-t2-c1", "da.md", Some("dispatch")),
        md(16, 3_300, 15),
        qs(17, 3_400, "director", 5),
        md(18, 3_500, 17),
        qs(19, 3_600, "director", 7),
        md(20, 3_700, 19),
        qs(21, 3_800, "actor-t1-c1", 6),
        md(22, 3_900, 21),
        qs(23, 4_000, "director", 8),
        md(24, 4_100, 23),
        qp(25, 4_200, "director", prm),
        md(26, 4_300, 25),
        q(27, 4_400, "director", "supervisor", "c.md", Some("consult")),
        md(28, 4_500, 27),
        q(29, 4_600, "stage", "actor-t1-c1", "n.md", Some("nudge")),
        md(30, 4_700, 29),
        q(31, 4_800, "producer", "writer", "p.md", Some("plan")),
        md(32, 4_900, 31),
        q(33, 5_000, "stage", "director", "notices/digest-10.md", None),
        md(34, 5_100, 33),
        q(35, 5_200, "writer", "director", "messages/hi.md", None),
        md(36, 5_300, 35),
        qm(37, 5_400, "user", "producer", None, None, None),
        md(38, 5_500, 37),
        qm(39, 5_600, "user", "producer", None, None, None),
        at(40, 6_000, "actor-t1-c1", PERMISSION_PROMPT),
        at(41, 6_000, "actor-t1-c1", PERMISSION_PROMPT),
        at(42, 6_200, "actor-t1-c1", "stalled"),
        at(43, 6_400, "director", "stalled"),
        q(
            44,
            6_350,
            "stage",
            "director",
            "notices/12-stalled.md",
            None,
        ),
        md(45, 6_400, 44),
    ];
    let sigs = sm(vec![(
        "acme-shop",
        vec![("director", vec![tu(5_150), lc(5_160)])],
    )]);
    let r = run_w(
        vec![stu("acme-shop", events, true, None)],
        sigs,
        BTreeMap::new(),
        None,
    );
    let wakes = r.studios[0].wakes.as_ref().unwrap();
    let cnt = |r| wakes.by_reason.get(&r).map_or(0, |b| b.wakes);
    for (r, exp) in [
        (RoleStart, 2),
        (DispatchBuild, 2),
        (DispatchAudit, 2),
        (ReviewD1, 1),
        (ReviewRework, 1),
        (ReworkActor, 1),
        (SupervisionVerdict, 1),
        (PermissionPrompt, 2),
        (GuardTrouble, 3),
        (Nudge, 1),
        (DesignRound, 1),
        (CoalescedDigest, 1),
        (RoleMail, 1),
        (UserMail, 1),
    ] {
        assert_eq!(cnt(r), exp, "{r:?}");
    }
    let dg = &wakes.by_reason[&CoalescedDigest];
    assert_eq!(
        (dg.coalesced_events, dg.llm_calls, dg.turns),
        (1, Some(2), 1)
    );
}

#[test]
fn attribution_ordering_window_anchors_llm_calls_and_mean_context() {
    use WakeReason::*;
    let events = vec![
        e(1, 1_000, "user", studio_kind()),
        st(2, 2_000, "director", "agy", "m"),
        q(3, 5_900, "stage", "director", "n.md", Some("nudge")),
        md(4, 6_000, 3),
        st(5, 2_000, "producer", "agy", "m"),
        st(6, 2_000, "writer", "agy", "m"),
    ];
    let sigs = sm(vec![(
        "acme-shop",
        vec![
            (
                "director",
                vec![tu(1_500), tu(2_000), tu(6_000), lc(7_000), lc(7_100)],
            ),
            ("producer", vec![tc(5_500, true)]),
            ("actor-t9-c1", vec![tu(5_600)]),
        ],
    )]);
    let ulv = vec![
        ul("director", 6_500, "m", 900, 100, (200, 100), Some(99)),
        ul("producer", 5_600, "m", 400, 50, (0, 0), Some(4)),
        ul("writer", 5_700, "m", 500, 50, (0, 0), None),
    ];
    let r = run_w(
        vec![stu("acme-shop", events, true, Some(ulv))],
        sigs,
        BTreeMap::new(),
        Some(5_000),
    );
    let w = r.studios[0].wakes.as_ref().unwrap();
    assert_eq!(w.unattributed_records, 1);
    let nu = &w.by_reason[&Nudge];
    assert_eq!(
        (nu.wakes, nu.llm_calls, nu.turns, nu.mean_context_tokens),
        (1, Some(3), 1, Some(400))
    );
    let rs = &w.by_reason[&RoleStart];
    assert_eq!(
        (
            rs.wakes,
            rs.tool_calls,
            rs.status_tool_calls,
            rs.llm_calls,
            rs.mean_context_tokens
        ),
        (0, 1, 1, Some(4), Some(225))
    );
}

#[test]
fn mixed_priced_and_unpriced_wakes_and_economy() {
    let events = vec![
        e(1, 1_000, "user", studio_kind()),
        e(2, 1_500, "director", task_created("t1", "code", 1)),
        e(3, 1_600, "director", task_created("t2", "code", 1)),
        st(4, 2_000, "actor-t1-c1", "agy", "agy-model"),
        st(5, 2_100, "actor-t2-c1", "devin", "devin-model"),
        dlv(6, 3_000, "t1", 1),
        rvw(7, 3_100, "t1", 1, Verdict::Accepted, false),
        dlv(8, 3_200, "t2", 1),
        rvw(9, 3_300, "t2", 1, Verdict::Accepted, false),
    ];
    let ulv = vec![
        ul("actor-t1-c1", 2_500, "agy-model", 100, 50, (0, 0), Some(2)),
        ul(
            "actor-t2-c1",
            2_600,
            "devin-model",
            300,
            100,
            (0, 0),
            Some(3),
        ),
    ];
    let prices = BTreeMap::from([("agy/agy-model".into(), price(2.0, 4.0))]);
    let r = run_w(
        vec![stu("acme-shop", events, false, Some(ulv))],
        Sigs::new(),
        prices,
        None,
    );
    let db = &r.studios[0].wakes.as_ref().unwrap().by_reason[&WakeReason::DispatchBuild];
    assert_eq!(
        (
            db.wakes,
            db.llm_calls,
            db.priced_records,
            db.unpriced_records,
            db.cost_micros_usd
        ),
        (2, Some(5), 1, 1, Some(400))
    );
    let ec = r.studios[0].accepted_tasks.as_ref().unwrap();
    assert_eq!(
        (
            ec.samples,
            ec.total.llm_calls.samples,
            ec.total.cost_micros_usd.samples
        ),
        (2, 2, 1)
    );
    assert_eq!(
        (
            ec.total.cost_micros_usd.p50,
            ec.total.cost_micros_usd.p90,
            ec.total.cost_micros_usd.total
        ),
        (Some(400), Some(400), Some(400))
    );
    assert_eq!(
        (
            ec.director_review.cost_micros_usd.samples,
            ec.director_review.cost_micros_usd.total
        ),
        (0, None)
    );
}

#[test]
fn accepted_tasks_economy_stages_window_pooling_remote_and_schema_v2() {
    let ev_a = vec![
        e(1, 1_000, "user", studio_kind()),
        st(2, 1_100, "director", "agy", "agy-model"),
        st(3, 1_150, "producer", "agy", "agy-model"),
        e(4, 1_200, "director", task_created("t1", "code", 1)),
        e(5, 1_300, "director", cast("t1", "actor-a", "a")),
        st(6, 1_500, "actor-t1-c1", "agy", "agy-model"),
        dlv(7, 2_000, "t1", 1),
        qs(8, 2_100, "director", 7),
        md(9, 2_200, 8),
        rvw(10, 2_500, "t1", 1, Verdict::ChangesRequested, true),
        qs(11, 2_600, "actor-t1-c1", 10),
        md(12, 2_700, 11),
        dlv(13, 5_100, "t1", 2),
        qs(14, 5_200, "director", 13),
        md(15, 5_300, 14),
        rvw(16, 5_400, "t1", 2, Verdict::Accepted, true),
        t_aud(17, 5_500, "t2"),
        svs(18, 5_600, "t1", 2, "t2", 16),
        st(19, 5_700, "actor-t2-c1", "agy", "agy-model"),
        sv(20, 6_000, "t2"),
        qs(21, 6_100, "director", 20),
        md(22, 6_200, 21),
        qs(23, 6_250, "producer", 20),
        md(24, 6_300, 23),
    ];
    let ev_b = vec![
        e(1, 1_000, "user", studio_kind()),
        e(2, 1_200, "director", task_created("t3", "code", 1)),
        st(3, 5_500, "actor-t3-c1", "agy", "agy-model"),
        dlv(4, 6_000, "t3", 1),
        rvw(5, 6_500, "t3", 1, Verdict::Accepted, false),
    ];
    let sigs = sm(vec![
        (
            "acme-shop",
            vec![
                ("actor-t1-c1", vec![tu(1_800), lc(3_000)]),
                ("director", vec![tu(2_300), tu(5_350), tu(6_250)]),
                ("actor-t2-c1", vec![tu(5_800)]),
            ],
        ),
        ("beta-api", vec![("actor-t3-c1", vec![tu(5_600)])]),
    ]);
    let u_a = vec![
        ul("actor-t1-c1", 1_900, "agy-model", 100, 0, (0, 0), None),
        ul("actor-t1-c1", 3_100, "agy-model", 200, 0, (0, 0), None),
        ul("director", 2_400, "agy-model", 50, 0, (0, 0), None),
        ul("director", 5_360, "agy-model", 60, 0, (0, 0), None),
        ul("actor-t2-c1", 5_900, "agy-model", 70, 0, (0, 0), None),
        ul("director", 6_260, "agy-model", 80, 0, (0, 0), None),
        ul("producer", 6_350, "agy-model", 10, 0, (0, 0), None),
    ];
    let u_b = vec![ul("actor-t3-c1", 5_700, "agy-model", 40, 0, (0, 0), None)];
    let prices = BTreeMap::from([("agy/agy-model".into(), price(1.0, 0.0))]);
    let rem = vec![e(1, 1_000, "user", studio_on_machine("host-b"))];
    let r = run_w(
        vec![
            stu("acme-shop", ev_a, true, Some(u_a)),
            stu("beta-api", ev_b, true, Some(u_b)),
            stu("gamma-remote", rem, false, None),
        ],
        sigs,
        prices,
        Some(5_000),
    );
    assert_eq!((r.schema_version, METRICS_SCHEMA_VERSION), (2, 2));
    let ae = r.studios[0].accepted_tasks.as_ref().unwrap();
    assert_eq!(
        (ae.samples, ae.accepted_with_follow_ups, ae.deliveries_mean),
        (1, 0, Some(2.0))
    );
    assert_eq!(
        (
            ae.build.cost_micros_usd.total,
            ae.director_review.cost_micros_usd.total,
            ae.supervision_audit.cost_micros_usd.total,
            ae.verdict_overhead.cost_micros_usd.total,
            ae.total.cost_micros_usd.total
        ),
        (Some(300), Some(110), Some(70), Some(90), Some(570))
    );
    assert!(r.studios[2].wakes.is_none() && r.studios[2].accepted_tasks.is_none());
    let al = r.all.accepted_tasks.as_ref().unwrap();
    assert_eq!(
        (
            al.samples,
            al.deliveries_mean,
            al.total.cost_micros_usd.total,
            al.total.cost_micros_usd.mean,
            al.total.cost_micros_usd.p50,
            al.total.cost_micros_usd.p90
        ),
        (2, Some(1.5), Some(610), Some(305.0), Some(305), Some(517))
    );
    let v = serde_json::to_value(&r).unwrap();
    assert_eq!(v["schema_version"], 2);
    assert!(v["all"]["wakes"].is_object() && v["all"]["accepted_tasks"].is_object());
    let del = compute_metrics_with_decisions(
        &MetricsInput {
            studios: vec![],
            hollywood_events: vec![],
            hollywood_include_unscoped: false,
            hollywood_signals: None,
            prices: BTreeMap::new(),
            since_ms: None,
            now_ms: 10_000,
        },
        &BTreeMap::new(),
    );
    assert_eq!(del.schema_version, 2);
}

#[test]
fn coalesced_settle_burst_folds_into_single_digest_wake_and_ignores_dup_delivery() {
    use WakeReason::*;
    let events = vec![
        e(1, 1_000, "user", studio_kind()),
        e(2, 1_100, "director", task_created("t1", "code", 1)),
        e(3, 1_150, "director", task_created("t2", "other", 1)),
        st(4, 1_200, "director", "agy", "m"),
        // Three queued messages settled back-to-back in one coalesced digest.
        q(
            5,
            10_000,
            "actor-t1-c1",
            "director",
            "messages/1-a.md",
            None,
        ),
        q(
            6,
            10_400,
            "actor-t2-c1",
            "director",
            "messages/2-b.md",
            None,
        ),
        q(7, 10_900, "writer", "director", "messages/3-c.md", None),
        md(8, 12_000, 5),
        md(9, 12_015, 6),
        md(10, 12_030, 7),
        // Distinct message queued AFTER the digest settled must remain separate.
        q(11, 12_100, "writer", "director", "messages/4-d.md", None),
        md(12, 12_200, 11),
        // Duplicate delivery of seq 11 (crash-retry repeat) must not turn it
        // into a coalesced digest or double-count wakes.
        md(13, 12_210, 11),
    ];
    let sigs = sm(vec![(
        "acme-shop",
        vec![("director", vec![tu(12_050), tu(12_250)])],
    )]);
    let r = run_w(
        vec![stu("acme-shop", events, true, None)],
        sigs,
        BTreeMap::new(),
        None,
    );
    let w = r.studios[0].wakes.as_ref().unwrap();
    let coal = &w.by_reason[&CoalescedDigest];
    assert_eq!((coal.wakes, coal.coalesced_events, coal.turns), (1, 3, 1));
    let mail = &w.by_reason[&RoleMail];
    assert_eq!((mail.wakes, mail.coalesced_events, mail.turns), (1, 0, 1));
    assert_eq!(w.total.wakes, 3); // RoleStart + 1 CoalescedDigest + 1 RoleMail
    assert_eq!(w.total.coalesced_events, 3);
}
