//! Coaching signals raised to wake Hollywood (`hnotice::owed`) without
//! keeping signal-detection rules coupled to `hnotice` or `hdeliver`.

use std::path::Path;

use backlot_model::event::Verdict;
use backlot_model::state::{DeliveryRecord, ReviewRecord, StudioState, Task, TaskStatus};
use backlot_model::summary::open_ask;

use crate::config::HollywoodCoachCfg;
use crate::hnotice::HNotice;

/// Compute all open coaching notices for one studio (`coach_muted`
/// suppresses all signals; finished studios raise no coaching signals).
pub(crate) fn notices_for_studio(
    studio: &str,
    state: &StudioState,
    studio_dir: Option<&Path>,
    cfg: HollywoodCoachCfg,
    now_ms: u64,
) -> Vec<HNotice> {
    if state.coach_muted || state.finished.is_some() {
        return Vec::new();
    }
    let mut out = Vec::new();
    out.extend(unverified_deliveries(studio, state, studio_dir));
    out.extend(rework_spirals(studio, state));
    if let Some(ask_notice) = open_producer_ask(studio, state, cfg, now_ms) {
        out.push(ask_notice);
    }
    out
}

/// Whether a queued `coach` wakeup notice for `(signal, source_seq)` in
/// `state` should be dropped before delivery to Hollywood.
pub(crate) fn stale_reason(state: &StudioState, signal: &str, source_seq: u64) -> Option<String> {
    if state.coach_muted {
        return Some("coaching muted".into());
    }
    match signal {
        "unverified_delivery" => unverified_delivery_stale_reason(state, source_seq),
        "rework_spiral" => rework_spiral_stale_reason(state, source_seq),
        "open_producer_ask" => open_producer_ask_stale_reason(state, source_seq),
        _ => Some("unknown coach signal".into()),
    }
}

fn unverified_deliveries(
    studio: &str,
    state: &StudioState,
    studio_dir: Option<&Path>,
) -> Vec<HNotice> {
    let mut out = Vec::new();
    for t in state.tasks.values() {
        if t.is_readonly_or_audit() || t.status != TaskStatus::Delivered {
            continue;
        }
        let Some(d) = t.deliveries.last() else {
            continue;
        };
        if !is_unverified_delivery_live(state, t, d) {
            continue;
        }
        let reviewer = t.reviewer();
        let report_path = match studio_dir {
            Some(dir) => dir.join(&d.report).display().to_string(),
            None => d.report.clone(),
        };
        let body = format!(
            "# {studio}: coach ({reviewer}, unverified_delivery)\n\n\
             task `{}` d{} (seq #{}) awaits `{reviewer}` review with no recorded verification (`checks` and `task.checked` both empty).\n\
             report: `{report_path}`\n\
             coach: `backlot hollywood coach --studio {studio} --to {reviewer} --about {} --signal unverified_delivery --text \"...\"`\n",
            t.id, d.n, d.seq, d.seq
        );
        out.push(HNotice {
            label: "coach",
            studio: Some(studio.to_string()),
            role: Some(reviewer.to_string()),
            source_seq: Some(d.seq),
            token: None,
            signal: Some("unverified_delivery"),
            body,
        });
    }
    out
}

fn is_unverified_delivery_live(state: &StudioState, t: &Task, d: &DeliveryRecord) -> bool {
    if t.is_readonly_or_audit() || t.status != TaskStatus::Delivered {
        return false;
    }
    if t.review_of(d.n).is_some() {
        return false;
    }
    let declared = state
        .studio
        .as_ref()
        .map_or(&[][..], |s| s.checks.as_slice());
    if !t.checks_missing(d.n, declared).is_empty() {
        return false;
    }
    d.checks.is_empty() && t.checked_of(d.n).next().is_none()
}

fn unverified_delivery_stale_reason(state: &StudioState, source_seq: u64) -> Option<String> {
    let found = state.tasks.values().find_map(|t| {
        t.deliveries
            .iter()
            .find(|d| d.seq == source_seq)
            .map(|d| (t, d))
    });
    let Some((t, d)) = found else {
        return Some("delivery gone".into());
    };
    if t.status.is_terminal() {
        return Some("task closed".into());
    }
    if t.review_of(d.n).is_some() {
        return Some("delivery reviewed".into());
    }
    if t.deliveries.iter().any(|o| o.seq > source_seq) {
        return Some("newer delivery landed".into());
    }
    if !is_unverified_delivery_live(state, t, d) {
        return Some("delivery verification changed".into());
    }
    None
}

fn rework_spirals(studio: &str, state: &StudioState) -> Vec<HNotice> {
    let cap = state.rework_cap();
    if cap < 1 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for t in state.tasks.values() {
        let Some((review, cap_rounds)) = active_rework_spiral(t, cap) else {
            continue;
        };
        let reviewer = t.reviewer();
        let conclusion = single_line(&review.conclusion, 140);
        let body = format!(
            "# {studio}: coach ({reviewer}, rework_spiral)\n\n\
             task `{}` hit {cap_rounds}/{cap} `changes-requested` rounds on its current cast (review seq #{}): {conclusion}\n\
             coach: `backlot hollywood coach --studio {studio} --to {reviewer} --about {} --signal rework_spiral --text \"...\"`\n",
            t.id, review.seq, review.seq
        );
        out.push(HNotice {
            label: "coach",
            studio: Some(studio.to_string()),
            role: Some(reviewer.to_string()),
            source_seq: Some(review.seq),
            token: None,
            signal: Some("rework_spiral"),
            body,
        });
    }
    out
}

fn active_rework_spiral(t: &Task, cap: u32) -> Option<(&ReviewRecord, u32)> {
    if cap < 1 || t.status != TaskStatus::Running {
        return None;
    }
    let current_cast_max_seq = t.casts.iter().map(|c| c.seq).max().unwrap_or(0);
    let mut cap_rounds: u32 = 0;
    let mut newest: Option<&ReviewRecord> = None;
    for r in &t.reviews {
        if r.verdict == Verdict::ChangesRequested && r.seq > current_cast_max_seq {
            cap_rounds += 1;
            if newest.is_none_or(|prev| r.seq > prev.seq) {
                newest = Some(r);
            }
        }
    }
    if cap_rounds != cap {
        return None;
    }
    let review = newest?;
    if t.deliveries.iter().any(|d| d.seq > review.seq) {
        return None;
    }
    Some((review, cap_rounds))
}

fn rework_spiral_stale_reason(state: &StudioState, source_seq: u64) -> Option<String> {
    let cap = state.rework_cap();
    let Some(t) = state
        .tasks
        .values()
        .find(|t| t.reviews.iter().any(|r| r.seq == source_seq))
    else {
        return Some("review gone".into());
    };
    if t.status.is_terminal() {
        return Some("task closed".into());
    }
    if t.deliveries.iter().any(|d| d.seq > source_seq) {
        return Some("newer delivery landed".into());
    }
    if active_rework_spiral(t, cap).is_none_or(|(r, _)| r.seq != source_seq) {
        return Some("rework spiral cleared".into());
    }
    None
}

fn open_producer_ask(
    studio: &str,
    state: &StudioState,
    cfg: HollywoodCoachCfg,
    now_ms: u64,
) -> Option<HNotice> {
    if open_producer_ask_exempt(state) {
        return None;
    }
    let ask = open_ask(state, "producer")?;
    let age_ms = now_ms.saturating_sub(ask.ts_ms);
    if age_ms < cfg.open_producer_ask_timeout_ms {
        return None;
    }
    let age = format_age(age_ms);
    let body = format!(
        "# {studio}: coach (producer, open_producer_ask)\n\n\
         `producer` has an unanswered ask (seq #{}) open for {age}.\n\
         coach: `backlot hollywood coach --studio {studio} --to producer --about {} --signal open_producer_ask --text \"...\"`\n",
        ask.seq, ask.seq
    );
    Some(HNotice {
        label: "coach",
        studio: Some(studio.to_string()),
        role: Some("producer".into()),
        source_seq: Some(ask.seq),
        token: None,
        signal: Some("open_producer_ask"),
        body,
    })
}

fn open_producer_ask_exempt(state: &StudioState) -> bool {
    state.requirement_version == 0 && !state.messages.iter().any(|m| m.from == "user")
}

fn open_producer_ask_stale_reason(state: &StudioState, source_seq: u64) -> Option<String> {
    if open_producer_ask_exempt(state) {
        return Some("bootstrap ask exempt".into());
    }
    if open_ask(state, "producer").is_some_and(|a| a.seq == source_seq) {
        None
    } else {
        Some("ask answered or superseded".into())
    }
}

fn single_line(raw: &str, max_chars: usize) -> String {
    let flat = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for ch in flat.chars().take(max_chars) {
        out.push(ch);
    }
    if flat.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn format_age(age_ms: u64) -> String {
    let secs = age_ms / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        let mins = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m{rem}s")
        }
    }
}
