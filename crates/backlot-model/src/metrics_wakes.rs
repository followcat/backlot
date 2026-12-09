//! Wake-reason attribution and accepted-task economy helpers (Direction H, AD-59).

use std::collections::BTreeMap;

use serde::Serialize;

use super::token_types::{RoleUsageLine, TokenPrice};
use super::tokens::{line_cost, runner_for, runner_map};
use super::types::StudioWakesMetrics;
use super::{RoleSignalSample, SignalSampleKind, StudioEventsInput, in_window};
use crate::event::{AuditVerdict, Event, EventKind, Verdict};
use crate::state::{StudioState, Task, TaskStatus, actor_task};

/// Canonical wake cause assigned to each wake in a role's timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeReason {
    DispatchBuild,
    DispatchAudit,
    ReviewD1,
    ReviewRework,
    ReworkActor,
    SupervisionVerdict,
    PermissionPrompt,
    GuardTrouble,
    Nudge,
    DesignRound,
    CoalescedDigest,
    RoleMail,
    UserMail,
    RoleStart,
}

/// Aggregated calls, tokens, and priced cost for one wake reason or total.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WakeReasonBucket {
    pub wakes: u64,
    pub coalesced_events: u64,
    pub llm_calls: Option<u64>,
    pub tool_calls: u64,
    pub status_tool_calls: u64,
    pub turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub mean_context_tokens: Option<u64>,
    pub cost_micros_usd: Option<u64>,
    pub priced_records: u64,
    pub unpriced_records: u64,
}

impl WakeReasonBucket {
    fn set_ctx(&mut self) {
        let ctx = self.input_tokens + self.cache_read_tokens + self.cache_write_tokens;
        let n = self.priced_records + self.unpriced_records;
        self.mean_context_tokens = self.llm_calls.filter(|&c| c > 0 && n > 0).map(|c| ctx / c);
    }
    fn sig(&mut self, cnt: &mut u64, k: SignalSampleKind) {
        if let SignalSampleKind::ToolCall { is_status } = k {
            self.tool_calls += 1;
            self.status_tool_calls += u64::from(is_status);
        } else {
            *cnt += 1;
            self.turns += u64::from(k == SignalSampleKind::Turn);
        }
    }
    fn usage(&mut self, l: &RoleUsageLine, cost: Option<u64>) {
        opt_add(&mut self.llm_calls, l.llm_calls);
        self.input_tokens += l.input_tokens;
        self.output_tokens += l.output_tokens;
        self.cache_read_tokens += l.cache_read_tokens.unwrap_or(0);
        self.cache_write_tokens += l.cache_write_tokens.unwrap_or(0);
        self.priced_records += u64::from(cost.is_some());
        self.unpriced_records += u64::from(cost.is_none());
        opt_add(&mut self.cost_micros_usd, cost);
    }
    pub(super) fn merge(&mut self, o: &Self) {
        macro_rules! s { ($($f:ident),+) => { $(self.$f += o.$f;)+ }; }
        s!(wakes, coalesced_events, tool_calls, status_tool_calls);
        s!(turns, input_tokens, output_tokens, cache_read_tokens);
        s!(cache_write_tokens, priced_records, unpriced_records);
        opt_add(&mut self.llm_calls, o.llm_calls);
        opt_add(&mut self.cost_micros_usd, o.cost_micros_usd);
        self.set_ctx();
    }
    fn finish(mut self, sig: u64, wakes: u64, r: WakeReason) -> Self {
        self.wakes = wakes;
        self.coalesced_events = wakes * u64::from(r == WakeReason::CoalescedDigest);
        if sig > 0 {
            self.llm_calls = Some(sig);
        }
        self.set_ctx();
        self
    }
}

pub(super) type TaskLifecycleEconomy = (u64, [WakeReasonBucket; 5]);
#[derive(Default)]
struct Acc(bool, [WakeReasonBucket; 2], [u64; 2]);
struct Slot(u64, WakeReason, Option<String>, Acc);
struct Tl(BTreeMap<String, Vec<Slot>>, Option<u64>, u64);
const TRB: &str =
    "attention|stalled|looping|no progress|lost|owed|over budget|denied|recovered|guard|trouble";

fn opt_add(dst: &mut Option<u64>, src: Option<u64>) {
    if let Some(v) = src {
        *dst = Some(dst.unwrap_or(0).saturating_add(v));
    }
}
fn has_perm(s: &str) -> bool {
    s.to_ascii_lowercase().contains("permission")
}
fn is_audit(st: &StudioState, t: &str) -> bool {
    st.tasks.get(t).is_some_and(Task::is_readonly_or_audit)
}
fn notice_stem(base: Option<&str>) -> Option<&str> {
    let b = base?.strip_suffix(".md")?;
    Some(match b.split_once('-') {
        Some((p, r)) if !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) => r,
        _ => b,
    })
}

fn ev_task(ev: &Event) -> Option<&str> {
    use EventKind::*;
    match &ev.kind {
        TaskCreated { task, .. } | TaskTier { task, .. } | TaskCast { task, .. } => Some(task),
        TaskState { task, .. } | TaskChecked { task, .. } | TaskFinding { task, .. } => Some(task),
        TaskPriority { task, .. } | TaskDelivered { task, .. } => Some(task),
        TaskReviewed { task, .. } | TaskSupervised { task, .. } => Some(task),
        TaskDisputed { task, .. } | DisputeDecided { task, .. } => Some(task),
        SupervisionStarted { task, .. } | SupervisionRetry { task, .. } => Some(task),
        SupervisionVerdict { task, .. } | SupervisionSkipped { task, .. } => Some(task),
        RoleRefused { role, task, .. } => task.as_deref().or_else(|| actor_task(role)),
        AttentionRaised { role, .. } | RoleStarted { role, .. } => actor_task(role),
        RoleResumed { role, .. } | RoleLost { role, .. } => actor_task(role),
        MessageQueued {
            to,
            for_role: f,
            prompt,
            ..
        } => actor_task(to)
            .or_else(|| f.as_deref().and_then(actor_task))
            .or_else(|| prompt.as_ref().and_then(|p| actor_task(&p.role)))
            .or_else(|| actor_task(&ev.by.role)),
        _ => None,
    }
}

fn classify(
    q: &Event,
    by: &BTreeMap<u64, &Event>,
    st: &StudioState,
) -> Option<(String, WakeReason, Option<String>)> {
    use EventKind as E;
    use WakeReason::*;
    let E::MessageQueued {
        to,
        file,
        purpose,
        source_seq,
        prompt,
        ..
    } = &q.kind
    else {
        return None;
    };
    let src_ev = source_seq.and_then(|s| by.get(&s).copied());
    let src = src_ev.map(|e| &e.kind);
    let tid = ev_task(q)
        .or_else(|| src_ev.and_then(ev_task))
        .map(str::to_string);
    let base = file.as_deref().and_then(|x| x.rsplit(['/', '\\']).next());
    let stem = notice_stem(base);
    let (ta, pd) = (actor_task(to).is_some(), purpose.as_deref());
    let audit = tid.as_deref().is_some_and(|t| is_audit(st, t));
    let rw = stem == Some("rework")
        || matches!(src, Some(E::TaskReviewed { verdict, .. }) if *verdict == Verdict::ChangesRequested)
        || matches!(src, Some(E::SupervisionVerdict { verdict, .. }) if *verdict == AuditVerdict::ChangesRequested);
    let dsg_pfx =
        |x: &str| x.starts_with("design-") || x.starts_with("req.") || x.starts_with("plan-");
    let perm = prompt.is_some()
        || matches!(src, Some(E::AttentionRaised { reason, .. }) if has_perm(reason));
    let grd = pd == Some("consult")
        || stem.is_some_and(|k| TRB.split('|').any(|x| x == k))
        || matches!(src, Some(E::AttentionRaised { .. } | E::RoleRefused { .. }));
    let sup = matches!(src, Some(E::SupervisionVerdict { .. }))
        || (matches!(to.as_str(), "director" | "producer")
            && matches!(stem, Some("supervision-passed" | "verdict" | "supervision")));
    let dp = pd == Some("dispatch")
        || (ta && matches!(src, Some(E::TaskCast { .. })))
        || (ta && matches!(stem, Some("dispatch" | "task-cast")));
    let dsg = pd == Some("plan")
        || stem == Some("req")
        || matches!(src, Some(E::ReqVersion { .. } | E::PlanPublished { .. }))
        || matches!(
            src,
            Some(E::DesignOpened { .. } | E::DesignEntry { .. } | E::DesignSigned { .. })
        )
        || base.is_some_and(dsg_pfx)
        || stem.is_some_and(dsg_pfx);
    let r = match () {
        _ if q.by.role == "user" => UserMail,
        _ if pd == Some("nudge") => Nudge,
        _ if base.is_some_and(|b| b.starts_with("digest-")) => CoalescedDigest,
        _ if perm => PermissionPrompt,
        _ if grd => GuardTrouble,
        _ if ta && !audit && rw => ReworkActor,
        _ if matches!(src, Some(E::TaskDelivered { delivery: 1, .. })) => ReviewD1,
        _ if matches!(src, Some(E::TaskDelivered { delivery: 2.., .. })) => ReviewRework,
        _ if sup => SupervisionVerdict,
        _ if dp && audit => DispatchAudit,
        _ if dp => DispatchBuild,
        _ if dsg => DesignRound,
        _ => RoleMail,
    };
    Some((to.clone(), r, tid))
}

impl Tl {
    fn attr(&mut self, role: &str, ts: u64, mut f: impl FnMut(&mut WakeReasonBucket, &mut u64)) {
        let iw = in_window(ts, self.1);
        let ws = self.0.get_mut(role).map_or(&mut [][..], Vec::as_mut_slice);
        let Some(i) = ws.partition_point(|w| w.0 <= ts).checked_sub(1) else {
            self.2 += u64::from(iw);
            return;
        };
        ws[i].3.0 |= iw;
        f(&mut ws[i].3.1[1], &mut ws[i].3.2[1]);
        if iw {
            f(&mut ws[i].3.1[0], &mut ws[i].3.2[0]);
        }
    }
}

fn build_timeline(events: &[Event], st: &StudioState, since: Option<u64>) -> Tl {
    use EventKind::*;
    use WakeReason::*;
    let mut ord: Vec<&Event> = events.iter().collect();
    ord.sort_by_key(|e| (e.ts_ms, e.seq));
    let by: BTreeMap<u64, &Event> = ord.iter().map(|e| (e.seq, *e)).collect();
    let mut m: BTreeMap<String, Vec<Slot>> = BTreeMap::new();
    for (i, ev) in ord.iter().enumerate() {
        let item = match &ev.kind {
            RoleStarted { role, .. } | RoleResumed { role, .. } => {
                let tid = actor_task(role).map(str::to_string);
                let r = match tid.as_deref() {
                    Some(t) if is_audit(st, t) => DispatchAudit,
                    Some(_) => DispatchBuild,
                    None => RoleStart,
                };
                Some((role.clone(), r, tid))
            }
            MessageDelivered { target: t } => by.get(t).and_then(|q| classify(q, &by, st)),
            AttentionRaised { role, reason, .. } => {
                let r = if has_perm(reason) {
                    PermissionPrompt
                } else {
                    GuardTrouble
                };
                let sup = ord[i + 1..].iter().take_while(|e| e.ts_ms == ev.ts_ms).any(|e| e.seq > ev.seq && matches!(&e.kind, MessageDelivered { target } if matches!(by.get(target).map(|q| &q.kind), Some(MessageQueued { to, .. }) if to == role)));
                let dup = m.get(role).is_some_and(|v| {
                    v.iter()
                        .rev()
                        .take_while(|w| w.0 == ev.ts_ms)
                        .any(|w| w.1 == r)
                });
                (!sup && !dup).then(|| (role.clone(), r, actor_task(role).map(str::to_string)))
            }
            _ => None,
        };
        if let Some((role, r, tid)) = item {
            let slot = Slot(ev.ts_ms, r, tid, Acc::default());
            m.entry(role).or_default().push(slot);
        }
    }
    Tl(m, since, 0)
}

pub(super) fn compute_studio_wakes(
    input: &StudioEventsInput,
    st: &StudioState,
    sigs: Option<&BTreeMap<String, Vec<RoleSignalSample>>>,
    since: Option<u64>,
    prices: &BTreeMap<String, TokenPrice>,
) -> Option<(StudioWakesMetrics, Vec<TaskLifecycleEconomy>)> {
    if sigs.is_none() && input.usage.is_none() {
        return None;
    }
    let mut tl = build_timeline(&input.events, st, since);
    for (role, v) in sigs.into_iter().flatten() {
        for s in v {
            tl.attr(role, s.ts_ms, |b, g| b.sig(g, s.kind));
        }
    }
    let runners = runner_map(&input.events);
    for l in input.usage.iter().flatten() {
        let c = line_cost(l, runner_for(l, &runners, st), prices);
        tl.attr(&l.role, l.ts_ms, |b, _| b.usage(l, c));
    }
    let mut by_reason = BTreeMap::<WakeReason, WakeReasonBucket>::new();
    let mut total = WakeReasonBucket::default();
    let mut acc_idx = BTreeMap::new();
    let mut tasks_out: Vec<TaskLifecycleEconomy> = Vec::new();
    for t in st.tasks.values().filter(|t| {
        t.status == TaskStatus::Accepted
            && !t.is_readonly_or_audit()
            && t.closed_ts_ms.is_some_and(|ts| in_window(ts, since))
    }) {
        acc_idx.insert(t.id.as_str(), tasks_out.len());
        tasks_out.push((t.deliveries.len() as u64, Default::default()));
    }
    let af = |t: &str| st.tasks.get(t)?.audit_for.as_ref().map(|a| &*a.task);
    for (role, wakes) in tl.0 {
        for Slot(ts, r, tid, Acc(win, [b0, b1], sig)) in wakes {
            let iw = in_window(ts, since);
            let tp = tid.as_deref().map(|t| af(t).unwrap_or(t));
            let tgt = match (actor_task(&role), role.as_str(), r) {
                (Some(t), _, _) => Some(af(t).map_or((t, 1), |p| (p, 3))),
                (None, "producer" | "director", WakeReason::SupervisionVerdict) => {
                    tp.map(|t| (t, 4))
                }
                (None, "director", _) => tp.map(|t| (t, 2)),
                _ => None,
            };
            if iw || win {
                let wb = b0.finish(sig[0], u64::from(iw), r);
                by_reason.entry(r).or_default().merge(&wb);
                total.merge(&wb);
            }
            if let Some((p, st_i)) = tgt
                && let Some(&idx) = acc_idx.get(p)
            {
                let wb = b1.finish(sig[1], 1, r);
                tasks_out[idx].1[0].merge(&wb);
                tasks_out[idx].1[st_i].merge(&wb);
            }
        }
    }
    let wakes = StudioWakesMetrics {
        unattributed_records: tl.2,
        by_reason,
        total,
    };
    Some((wakes, tasks_out))
}
