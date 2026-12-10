//! Compact default `backlot status` (S7-4b): the active studio only.
use backlot_model::event::{CANNOT_RESUME, STALLED, age_short};
use backlot_model::state::{StudioState, TaskStatus};
use backlot_model::summary::Work;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::render::{fmt_ms, waiting_word, working_parts};

pub fn status_compact(
    name: &str,
    state: &StudioState,
    failed: &BTreeMap<String, String>,
    now_ms: u64,
    live: &crate::live::LiveView,
) -> String {
    let mut out = String::new();
    let Some(studio) = &state.studio else {
        return format!("studio {name}: no events yet\n");
    };
    let badge = match studio.mode {
        backlot_model::event::StudioMode::Experimental => " [experimental]",
        backlot_model::event::StudioMode::Standard => "",
    };
    let kind = state
        .kind
        .map(|k| format!(", kind {k}"))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "studio {name}: \"{}\" ({:?}{kind}){badge}",
        studio.title, studio.mode
    );
    if !state.unknown_kinds.is_empty() {
        let msg = backlot_model::refusal::upgrade_required_message(
            state.unknown_kinds.iter().map(String::as_str),
        );
        let _ = writeln!(out, "  warning: {msg}");
    }
    if let Some(h) = &state.halted {
        let age = age_short(now_ms.saturating_sub(h.since_ms));
        let _ = writeln!(out, "  halted: by {} ({age} ago) — {}", h.by, h.reason);
    }
    if let Some(p) = &state.parked {
        let who = if p.by == "stage" {
            "auto".to_string()
        } else {
            format!("by {}", p.by)
        };
        let age = age_short(now_ms.saturating_sub(p.since_ms));
        let reason = p.reason.as_deref().unwrap_or("");
        let _ = writeln!(out, "  parked since {age} ({who}) — {reason}");
    }
    if let Some(a) = state
        .open_attention()
        .find(|a| a.role == "producer" && matches!(a.reason.as_str(), STALLED | CANNOT_RESUME))
    {
        let _ = writeln!(out, "  producer alert: {} — {}", a.reason, a.detail);
    }
    let design = if studio.design_gate.is_off() {
        String::new()
    } else {
        format!(" · design {}", state.design_phase().as_str())
    };
    let req = if state.requirement_version == 0 {
        "req none".to_string()
    } else {
        format!("req v{}", state.requirement_version)
    };
    let actors = backlot_model::limits::live_actors(state);
    let _ = writeln!(
        out,
        "  {req}{design} · actors {actors}/{}",
        studio.max_actors
    );
    let _ = writeln!(out, "  roles:");
    if !live.running {
        let _ = writeln!(out, "    stage not running");
    }
    let held = backlot_model::limits::held(state);
    let mut roles: BTreeSet<String> = BTreeSet::new();
    for (role, r) in &state.roles {
        if r.live || held.contains_key(role) || failed.contains_key(role) {
            roles.insert(role.clone());
        }
    }
    for (studio_name, role) in live.work.keys() {
        if studio_name == name {
            roles.insert(role.clone());
        }
    }
    for role in held.keys().chain(failed.keys()) {
        roles.insert(role.clone());
    }
    let fixed = ["producer", "director", "writer", "supervisor"];
    let mut order: Vec<String> = roles.iter().cloned().collect();
    order.sort_by_key(|r| fixed.iter().position(|f| f == r).unwrap_or(fixed.len()));
    for role in order {
        let rstate = state.roles.get(&role);
        let life = match (held.get(&role), rstate) {
            (Some(h), _) => h.waiting_text(),
            (_, Some(r)) if r.live => "live".to_string(),
            (_, Some(r)) if r.closed => "closed".to_string(),
            (_, Some(_)) => "lost".to_string(),
            _ => "not started".to_string(),
        };
        let key = (name.to_string(), role.clone());
        let doing = match live.work.get(&key) {
            Some(Work::Working) => format!(
                " · {}",
                working_parts(
                    rstate.map_or(0, |r| r.since_ms),
                    state.progress.get(&role),
                    live.running_cmds.get(&key),
                    now_ms,
                )
            ),
            Some(Work::Waiting) => {
                format!(" · {}", waiting_word(live.idle_since(name, &role), now_ms))
            }
            Some(Work::Blocked) => " · blocked".to_string(),
            None => String::new(),
        };
        let ident = rstate
            .and_then(|r| r.actor.clone())
            .map(|a| a.model)
            .unwrap_or_default();
        let space = if ident.is_empty() { "" } else { " " };
        let error = failed
            .get(&role)
            .map(|e| format!(" — last turn failed: {e}"))
            .unwrap_or_default();
        let _ = writeln!(out, "    {role:<12}{space}{ident} ({life}){doing}{error}");
    }
    let mut active = String::new();
    let (mut accepted, mut abandoned, mut taken) = (0u32, 0u32, 0u32);
    for t in state.tasks.values() {
        match t.status {
            TaskStatus::Accepted | TaskStatus::PartiallyAccepted => accepted += 1,
            TaskStatus::Abandoned => abandoned += 1,
            TaskStatus::TakenOver => taken += 1,
            s if !s.is_terminal() => {
                let mut line = format!(
                    "  {:<4} {:<10} {:<16} \"{}\"",
                    t.id,
                    t.task_kind,
                    format!("{s:?}").to_lowercase(),
                    t.title
                );
                if t.is_behind(state.requirement_version) {
                    line.push_str(" BEHIND");
                }
                let open = t.open_dependencies(state);
                if !open.is_empty() {
                    let _ = write!(line, " waits for {}", open.join(", "));
                }
                let _ = writeln!(active, "{line}");
            }
            _ => {}
        }
    }
    if state.tasks.is_empty() {
        let _ = writeln!(out, "  tasks: none");
    } else {
        if !active.is_empty() {
            let _ = writeln!(out, "  tasks:");
            out.push_str(&active);
        }
        if accepted + abandoned + taken > 0 {
            let extra = if taken > 0 {
                format!(", {taken} taken over")
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "  tasks (done): {accepted} accepted, {abandoned} abandoned{extra} (--full to list)"
            );
        }
    }
    let pending = state
        .messages
        .iter()
        .filter(|m| !m.delivered && !m.dropped)
        .count();
    if pending > 0 {
        let _ = writeln!(out, "  messages: {pending} queued");
    }
    if let Some(r) = state.reports.last() {
        let _ = writeln!(out, "  latest report: #{} ({})", r.seq, r.node);
    }
    let open: Vec<_> = state.open_attention().collect();
    if open.is_empty() {
        let _ = writeln!(out, "  attention: none");
    } else {
        let _ = writeln!(out, "  attention:");
        for a in open {
            let _ = writeln!(out, "    {}: {} — {}", a.role, a.reason, a.detail);
        }
    }
    for s in backlot_model::steps::next_steps(state) {
        if let Some(ask) = backlot_model::steps::ask_hold(state, &s) {
            let _ = writeln!(
                out,
                "  next: {} — {}, waiting on your answer to ask #{}",
                s.label, s.owner, ask.seq
            );
        } else {
            let _ = writeln!(
                out,
                "  next: {} — {}, owed {}",
                s.label,
                s.owner,
                fmt_ms(now_ms.saturating_sub(s.since_ms))
            );
        }
    }
    out
}
