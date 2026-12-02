//! `backlot scorecard` and the scorecard written at `studio finish`:
//! a read-only reduction of one studio's ledger to its capability
//! measures (0.5.x D1). The finish never depends on it — a compute
//! error is logged and the finish goes on.

use std::fs;
use std::path::Path;

use backlot_model::event::Event;
use backlot_model::metrics::scorecard::{Scorecard, ScorecardInput, compute_scorecard};
use backlot_model::usage::UsageTotals;

use crate::args::Common;
use crate::cli::{Env, Fail};
use crate::metrics_render::{fmt_opt_dur, fmt_pct, fmt_ratio, push_line};
use crate::store::{self, StoreError};

const LABEL_W: usize = 21;

fn load_events(dir: &Path) -> Result<Vec<Event>, Fail> {
    match store::load_events(dir) {
        Ok((events, _)) => Ok(events),
        Err(StoreError::Io(e)) => Err(Fail::refused(format!("{}: {e}", dir.display()))),
        Err(StoreError::Corrupt(c)) => Err(Fail::refused(c.to_string())),
        Err(_) => Err(Fail::refused("unexpected ledger store error")),
    }
}

fn compute(base: &Path, studio: &str) -> Result<Scorecard, Fail> {
    let dir = store::studio_dir(base, studio);
    let events = load_events(&dir)?;
    Ok(compute_scorecard(&ScorecardInput {
        studio: studio.to_string(),
        events,
    }))
}

/// Execute `backlot scorecard [--studio <id>] [--json]`.
pub(crate) fn scorecard(
    common: &Common,
    env: &Env,
    base: &Path,
    json: bool,
) -> Result<String, Fail> {
    let studio = crate::cli::studio_name(common, env)?;
    let resolved = crate::cli::resolve_base(env, common, base, &studio)?;
    crate::verbs::require_studio_dir(&store::studio_dir(&resolved, &studio), &studio)?;
    let sc = compute(&resolved, &studio)?;
    if json {
        serde_json::to_string_pretty(&sc).map_err(|e| Fail::refused(e.to_string()))
    } else {
        Ok(render_table(&sc))
    }
}

/// Write `scorecard.json` and `scorecard.md` into the studio dir at
/// finish. Best effort: a compute or write error is logged, never
/// raised, so a finish is never refused for it. Returns the lines that
/// name the files, for the finish output.
pub(crate) fn write_at_finish(base: &Path, studio: &str) -> Option<String> {
    let dir = store::studio_dir(base, studio);
    match compute(base, studio).and_then(|sc| write_files(&dir, &sc)) {
        Ok(()) => Some(format!(
            "scorecard written: {} and {}",
            dir.join("scorecard.json").display(),
            dir.join("scorecard.md").display()
        )),
        Err(e) => {
            eprintln!("stage: scorecard not written for {studio}: {}", e.message());
            None
        }
    }
}

fn write_files(dir: &Path, sc: &Scorecard) -> Result<(), Fail> {
    let json = serde_json::to_string_pretty(sc).map_err(|e| Fail::refused(e.to_string()))?;
    fs::write(dir.join("scorecard.json"), format!("{json}\n"))
        .map_err(|e| Fail::refused(format!("scorecard.json: {e}")))?;
    fs::write(dir.join("scorecard.md"), render_md(sc))
        .map_err(|e| Fail::refused(format!("scorecard.md: {e}")))?;
    Ok(())
}

fn row(out: &mut String, label: &str, body: String) {
    push_line(out, &format!("{label:<LABEL_W$}  {body}"));
}

/// A deterministic table within `<= 100` columns, in `metrics_render`'s
/// style.
pub(crate) fn render_table(sc: &Scorecard) -> String {
    let mut out = String::new();
    let mut hdr = format!("backlot scorecard ({})", sc.studio);
    if sc.unknown_events_skipped > 0 {
        hdr.push_str(&format!(
            " [unknown skipped: {}]",
            sc.unknown_events_skipped
        ));
    }
    push_line(&mut out, &hdr);

    let fp = &sc.first_pass;
    row(
        &mut out,
        "first pass & rework",
        format!(
            "delivered {}  1st-pass {} ({}/{})  rework mean {}  max {}",
            fp.delivered_tasks,
            fmt_pct(fp.first_pass_accept_rate),
            fp.first_delivery_accepted,
            fp.delivered_tasks,
            fmt_ratio(fp.rework_rounds_mean),
            fp.rework_rounds_max
                .map_or_else(|| "-".into(), |m| m.to_string()),
        ),
    );

    row(
        &mut out,
        "supervision 1st pass",
        format!(
            "director 1st {} ({}/{})  AD-2 1st {} ({}/{})",
            fmt_pct(fp.director_first_pass_rate),
            fp.first_delivery_accepted,
            fp.delivered_tasks,
            fmt_pct(fp.first_pass_rate),
            fp.first_pass_accepted,
            fp.delivered_tasks,
        ),
    );
    row(
        &mut out,
        "supervision send-back",
        format!(
            "delivery-1 send-backs {} ({}/{})  skipped {}  overruled {}",
            fmt_pct(fp.send_back_rate),
            fp.send_back_tasks,
            fp.delivered_tasks,
            fp.supervision_skipped,
            fp.overruled_disputes,
        ),
    );

    let i = &sc.interventions;
    row(
        &mut out,
        "person interventions",
        format!(
            "asks {}  approvals {}  takeovers {}  person-only {}",
            i.asks_to_user, i.person_approvals, i.takeovers, i.person_only_commands,
        ),
    );

    let e = &sc.time_to_first_evidence;
    row(
        &mut out,
        "time to first evidence",
        format!(
            "delivery p50 {}  pass-check p50 {}  ({} / {} samples)",
            fmt_opt_dur(e.dispatch_to_first_delivery_p50_ms),
            fmt_opt_dur(e.dispatch_to_first_passing_check_p50_ms),
            e.dispatch_to_first_delivery_samples,
            e.dispatch_to_first_passing_check_samples,
        ),
    );

    let r = &sc.refusals_and_prompts;
    row(
        &mut out,
        "refusals & prompts",
        format!(
            "guard refusals {}  permission prompts {}",
            r.guard_refusals, r.permission_prompts,
        ),
    );

    let c = &sc.cost;
    let cost_body = if c.deliveries_with_usage == 0 {
        "tokens -  cost -  per accepted -".to_string()
    } else {
        let tokens = UsageTotals::tokens(c.total_tokens);
        let cost = UsageTotals::cost(c.cost_micros_usd.unwrap_or(0));
        let per_tok = c
            .tokens_per_accepted_task
            .map_or_else(|| "-".into(), |t| UsageTotals::tokens(t.round() as u64));
        let per_cost = c
            .cost_micros_per_accepted_task
            .map_or_else(|| "-".into(), |v| UsageTotals::cost(v.round() as u64));
        format!(
            "tokens {tokens}  cost {cost}  per accepted {per_tok} tok / {per_cost} ({} tasks)",
            c.accepted_tasks,
        )
    };
    row(&mut out, "cost", cost_body);

    let d = &sc.defects_after_accept;
    row(
        &mut out,
        "defects after accept",
        format!(
            "findings {}  reopened tasks {}",
            d.findings_after_accept, d.reopened_tasks,
        ),
    );
    out
}

fn opt_or_dash<T: ToString>(v: Option<T>) -> String {
    v.map_or_else(|| "-".into(), |v| v.to_string())
}

fn render_md(sc: &Scorecard) -> String {
    let fp = &sc.first_pass;
    let i = &sc.interventions;
    let e = &sc.time_to_first_evidence;
    let r = &sc.refusals_and_prompts;
    let c = &sc.cost;
    let d = &sc.defects_after_accept;
    let usage = if c.deliveries_with_usage == 0 {
        "-".to_string()
    } else {
        format!(
            "{} tokens, {}",
            c.total_tokens,
            UsageTotals::cost(c.cost_micros_usd.unwrap_or(0))
        )
    };
    let per_accepted = if c.deliveries_with_usage == 0 || c.accepted_tasks == 0 {
        "-".to_string()
    } else {
        format!(
            "{} tokens, {}",
            c.tokens_per_accepted_task.unwrap_or(0.0).round() as u64,
            UsageTotals::cost(c.cost_micros_per_accepted_task.unwrap_or(0.0).round() as u64)
        )
    };
    let mut out = String::new();
    out.push_str(&format!("# Capability scorecard: {}\n\n", sc.studio));
    if sc.unknown_events_skipped > 0 {
        out.push_str(&format!(
            "Unknown events skipped: {} of {}.\n\n",
            sc.unknown_events_skipped, sc.events_total
        ));
    }
    out.push_str("## First pass and rework\n\n");
    out.push_str(&format!(
        "- Delivered tasks: {} ({} accepted on the first delivery, {})\n",
        fp.delivered_tasks,
        fp.first_delivery_accepted,
        fmt_pct(fp.first_pass_accept_rate)
    ));
    out.push_str(&format!(
        "- Rework rounds per task (across casts): mean {}, max {}\n",
        fmt_ratio(fp.rework_rounds_mean),
        opt_or_dash(fp.rework_rounds_max)
    ));
    out.push_str(&format!(
        "- Supervision-aware first pass (AD-2): {} ({}/{}), director-only {} ({}/{})\n",
        fmt_pct(fp.first_pass_rate),
        fp.first_pass_accepted,
        fp.delivered_tasks,
        fmt_pct(fp.director_first_pass_rate),
        fp.first_delivery_accepted,
        fp.delivered_tasks
    ));
    out.push_str(&format!(
        "- Delivery-1 supervision send-backs: {} ({}/{}), skipped {}, overruled disputes {}\n\n",
        fmt_pct(fp.send_back_rate),
        fp.send_back_tasks,
        fp.delivered_tasks,
        fp.supervision_skipped,
        fp.overruled_disputes
    ));
    out.push_str("## Person interventions\n\n");
    out.push_str(&format!(
        "- Asks to the user {}, approvals by the person {}, takeovers {}, person-only commands {}\n\n",
        i.asks_to_user, i.person_approvals, i.takeovers, i.person_only_commands
    ));
    out.push_str("## Time to first evidence\n\n");
    out.push_str(&format!(
        "- Dispatch to first delivery: p50 {} ({} samples)\n",
        fmt_opt_dur(e.dispatch_to_first_delivery_p50_ms),
        e.dispatch_to_first_delivery_samples
    ));
    out.push_str(&format!(
        "- Dispatch to first passing check: p50 {} ({} samples)\n\n",
        fmt_opt_dur(e.dispatch_to_first_passing_check_p50_ms),
        e.dispatch_to_first_passing_check_samples
    ));
    out.push_str("## Refusals and prompts\n\n");
    out.push_str(&format!(
        "- Guard refusals {}, permission prompts raised {}\n\n",
        r.guard_refusals, r.permission_prompts
    ));
    out.push_str("## Cost\n\n");
    out.push_str(&format!(
        "- Usage-recorded deliveries: {}, tokens: {}\n",
        c.deliveries_with_usage, usage
    ));
    out.push_str(&format!(
        "- Per accepted task ({} accepted): {}\n\n",
        c.accepted_tasks, per_accepted
    ));
    out.push_str("## Defects after accept\n\n");
    out.push_str(&format!(
        "- Findings against an accepted delivery {}, reopened tasks {}\n",
        d.findings_after_accept, d.reopened_tasks
    ));
    out
}
