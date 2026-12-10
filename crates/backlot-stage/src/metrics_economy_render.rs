//! <=100-column renderer for wake-reason and accepted-task economy tables.

use backlot_model::metrics::{
    AcceptedTasksEconomy, EconomyStageSummary, MetricDist, MetricsReport, StudioWakesMetrics,
    WakeReason, WakeReasonBucket,
};

use crate::metrics_render::{pad_left_col, push_line};

fn reason_name(r: WakeReason) -> &'static str {
    match r {
        WakeReason::DispatchBuild => "dispatch_build",
        WakeReason::DispatchAudit => "dispatch_audit",
        WakeReason::ReviewD1 => "review_d1",
        WakeReason::ReviewRework => "review_rework",
        WakeReason::ReworkActor => "rework_actor",
        WakeReason::SupervisionVerdict => "supervision_verdict",
        WakeReason::PermissionPrompt => "permission_prompt",
        WakeReason::GuardTrouble => "guard_trouble",
        WakeReason::Nudge => "nudge",
        WakeReason::DesignRound => "design_round",
        WakeReason::CoalescedDigest => "coalesced_digest",
        WakeReason::RoleMail => "role_mail",
        WakeReason::UserMail => "user_mail",
        WakeReason::RoleStart => "role_start",
    }
}

fn fmt_compact_u64(n: u64) -> String {
    if n >= 100_000_000_000 {
        format!("{:.0}b", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000_000 {
        format!("{:.1}b", n as f64 / 1_000_000_000.0)
    } else if n >= 10_000_000 {
        format!("{:.0}m", n as f64 / 1_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}m", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.0}k", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn fmt_count(n: u64) -> String {
    if n >= 1_000_000 {
        fmt_compact_u64(n)
    } else {
        n.to_string()
    }
}

fn fmt_opt_count(v: Option<u64>) -> String {
    v.map_or_else(|| "-".into(), fmt_count)
}

fn fmt_tokens(v: Option<u64>) -> String {
    v.map_or_else(|| "-".into(), fmt_compact_u64)
}

fn fmt_cost(micros: Option<u64>) -> String {
    let Some(m) = micros else {
        return "-".into();
    };
    let d = m as f64 / 1_000_000.0;
    if d >= 1_000.0 {
        format!("${d:.0}")
    } else if d >= 10.0 {
        format!("${d:.2}")
    } else {
        format!("${d:.4}")
    }
}

fn fmt_pair(d: &MetricDist, fmt: fn(Option<u64>) -> String) -> String {
    if d.p50.is_none() && d.p90.is_none() {
        "-".into()
    } else {
        format!("{}/{}", fmt(d.p50), fmt(d.p90))
    }
}

fn push_wake_row(out: &mut String, label: &str, b: &WakeReasonBucket) {
    let line = format!(
        "{} {:>6} {:>7} {:>7} {:>6} {:>6} {:>7} {:>9} {:>6}",
        pad_left_col(label, 19),
        fmt_count(b.wakes),
        fmt_opt_count(b.llm_calls),
        fmt_count(b.tool_calls),
        fmt_count(b.status_tool_calls),
        fmt_count(b.coalesced_events),
        fmt_tokens(b.mean_context_tokens),
        fmt_cost(b.cost_micros_usd),
        fmt_count(b.unpriced_records),
    );
    push_line(out, &line);
}

fn push_wakes_section(out: &mut String, wakes: Option<&StudioWakesMetrics>) {
    push_line(out, "");
    push_line(out, "wakes by reason (cost covers priced records only):");
    let Some(w) = wakes else {
        push_line(out, "  n/a");
        return;
    };
    push_line(
        out,
        &format!(
            "{} {:>6} {:>7} {:>7} {:>6} {:>6} {:>7} {:>9} {:>6}",
            pad_left_col("reason", 19),
            "wakes",
            "llm",
            "tool",
            "stat",
            "coal",
            "ctx",
            "cost",
            "unp",
        ),
    );
    for (reason, bucket) in &w.by_reason {
        push_wake_row(out, reason_name(*reason), bucket);
    }
    push_wake_row(out, "total", &w.total);
    if w.unattributed_records > 0 {
        push_line(
            out,
            &format!(
                "note: {} signal/usage record(s) not attributed to a wake",
                w.unattributed_records
            ),
        );
    }
}

fn push_stage_row(out: &mut String, name: &str, s: &EconomyStageSummary) {
    let line = format!(
        "{} {:>12}  {:>13}  {:>12}  {:>15}  {:>8}",
        pad_left_col(name, 17),
        fmt_pair(&s.llm_calls, fmt_opt_count),
        fmt_pair(&s.tool_calls, fmt_opt_count),
        fmt_pair(&s.total_tokens, fmt_tokens),
        fmt_pair(&s.cost_micros_usd, fmt_cost),
        fmt_cost(s.cost_micros_usd.total),
    );
    push_line(out, &line);
}

fn push_accepted_economy_section(out: &mut String, eco: Option<&AcceptedTasksEconomy>) {
    push_line(out, "");
    push_line(out, "accepted task economy (build + review + audit):");
    let Some(e) = eco else {
        push_line(out, "  n/a");
        return;
    };
    if e.samples == 0 {
        push_line(out, "  samples: 0 (no accepted non-audit tasks in window)");
        return;
    }
    let deliv = e
        .deliveries_mean
        .map_or_else(|| "-".into(), |m| format!("{m:.2}"));
    push_line(
        out,
        &format!("samples: {}, deliveries_mean: {deliv}", e.samples),
    );
    push_line(
        out,
        &format!(
            "{} {:>12}  {:>13}  {:>12}  {:>15}  {:>8}",
            pad_left_col("stage", 17),
            "llm(p50/p90)",
            "tool(p50/p90)",
            "tok(p50/p90)",
            "cost(p50/p90)",
            "cost-tot",
        ),
    );
    for (name, stage) in [
        ("total", &e.total),
        ("build", &e.build),
        ("director_review", &e.director_review),
        ("supervision_audit", &e.supervision_audit),
        ("verdict_overhead", &e.verdict_overhead),
    ] {
        push_stage_row(out, name, stage);
    }
    if e.total.cost_micros_usd.samples < e.samples {
        push_line(
            out,
            &format!(
                "note: cost covers {}/{} priced tasks",
                e.total.cost_micros_usd.samples, e.samples
            ),
        );
    }
}

/// Append wake-reason and accepted-task economy sections from `report.all`.
pub(crate) fn push_economy_sections(out: &mut String, report: &MetricsReport) {
    push_wakes_section(out, report.all.wakes.as_ref());
    push_accepted_economy_section(out, report.all.accepted_tasks.as_ref());
    if report
        .studios
        .iter()
        .any(|s| s.wakes.is_none() || s.accepted_tasks.is_none())
    {
        push_line(
            out,
            "note: remote studio wake/economy logs unavailable on hub",
        );
    }
}
