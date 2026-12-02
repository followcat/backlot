//! <=100-column renderer for the per-role token usage metrics section.

use backlot_model::metrics::{MetricsReport, StudioMetrics, TokenUsageBucket};

use crate::metrics_render::{pad_left_col, push_line};

fn fmt_tokens(v: Option<u64>) -> String {
    match v {
        None => "null".into(),
        Some(n) if n >= 1_000_000 => format!("{:.1}m", n as f64 / 1_000_000.0),
        Some(n) if n >= 10_000 => format!("{:.0}k", n as f64 / 1_000.0),
        Some(n) if n >= 1_000 => format!("{:.1}k", n as f64 / 1_000.0),
        Some(n) => n.to_string(),
    }
}

fn fmt_cost(micros: Option<u64>) -> String {
    micros.map_or_else(
        || "null".into(),
        |m| format!("${:.4}", m as f64 / 1_000_000.0),
    )
}

fn push_tokens_row(out: &mut String, name: &str, t: &TokenUsageBucket) {
    let missing = if t.roles_missing > 0 {
        format!("+{}miss", t.roles_missing)
    } else {
        String::new()
    };
    let line = format!(
        "{}  {:>8}  {:>8}  {:>8}  {:>8}  {:>5}  {:>9} {:>6}",
        pad_left_col(name, 22),
        fmt_tokens(t.input_tokens),
        fmt_tokens(t.output_tokens),
        fmt_tokens(t.cache_read_tokens),
        fmt_tokens(t.cache_write_tokens),
        t.turns,
        fmt_cost(t.cost_micros_usd),
        missing,
    );
    push_line(out, &line);
}

fn push_studio_tokens(out: &mut String, s: &StudioMetrics) {
    let Some(tokens) = &s.tokens else {
        push_line(out, &format!("{}  n/a", pad_left_col(&s.studio, 22)));
        return;
    };
    let rows = [
        ("build", &tokens.build_actor),
        ("audit", &tokens.audit_actor),
        ("producer", &tokens.producer),
        ("director", &tokens.director),
        ("writer", &tokens.writer),
        ("supervisor", &tokens.supervisor),
    ];
    for (name, bucket) in rows {
        if bucket.turns > 0 || bucket.roles_missing > 0 {
            push_tokens_row(out, &format!("{} {name}", s.studio), bucket);
        }
    }
    for (role, bucket) in &tokens.roles {
        push_tokens_row(out, &format!("  {role}"), bucket);
    }
}

pub(crate) fn push_tokens_section(out: &mut String, report: &MetricsReport) {
    push_line(out, "");
    push_line(
        out,
        "tokens (input/output/cache-read/cache-write; cost is complete priced cost):",
    );
    push_line(
        out,
        "role/bucket                input    output   cache-r  cache-w turns       cost  miss",
    );
    for s in &report.studios {
        push_studio_tokens(out, s);
    }
    match &report.all.tokens {
        Some(a) => {
            if let Some(t) = &a.total {
                push_tokens_row(out, "ALL total", t);
            }
            for (name, bucket) in [
                ("ALL build", &a.build_actor),
                ("ALL audit", &a.audit_actor),
                ("ALL producer", &a.producer),
                ("ALL director", &a.director),
                ("ALL writer", &a.writer),
                ("ALL supervisor", &a.supervisor),
            ] {
                if let Some(bucket) = bucket
                    && (bucket.turns > 0 || bucket.roles_missing > 0)
                {
                    push_tokens_row(out, name, bucket);
                }
            }
        }
        None => push_line(out, "ALL                     n/a"),
    }
    if report
        .all
        .tokens
        .as_ref()
        .is_none_or(|t| t.studios_unavailable > 0)
    {
        push_line(out, "note: remote studio usage files unavailable on hub");
    }
}
