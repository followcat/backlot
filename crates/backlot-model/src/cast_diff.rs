//! The readable diff a cast change prints: `backlot studio cast set
//! --dry-run` and a `cast` card's `card show` both show what the file
//! changes — added, removed and changed candidates, limits, checks,
//! timings and the fixed roles' identities.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::cast::CastSettings;
use crate::event::{ActorIdentity, Candidate, CheckDecl};

/// One fixed role's identity before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityRow {
    pub role: String,
    pub was: ActorIdentity,
    pub now: ActorIdentity,
}

/// One candidate that appeared, left or changed (`None` on the side it
/// is not on).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateRow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Candidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<Candidate>,
}

/// One runner's limit before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitRow {
    pub runner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<u32>,
}

/// One role kind's compaction threshold before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionRow {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<u32>,
}

/// One declared check before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<CheckDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<CheckDecl>,
}

/// A scalar setting before and after, as it prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValueRow {
    pub field: String,
    pub was: String,
    pub now: String,
}

/// Everything a cast file changes, in a stable order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastDiff {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<IdentityRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<CandidateRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<LimitRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compaction: Vec<CompactionRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<ValueRow>,
}

impl CastDiff {
    pub fn is_empty(&self) -> bool {
        self.roles.is_empty()
            && self.candidates.is_empty()
            && self.limits.is_empty()
            && self.compaction.is_empty()
            && self.checks.is_empty()
            && self.fields.is_empty()
    }

    /// The fixed roles that moved, with the new identity — the ones
    /// carried out as `role.recast` alongside the settings event, so
    /// the stage swaps a live terminal the way a recast makes it.
    pub fn moved_roles(&self) -> impl Iterator<Item = (&str, &ActorIdentity)> {
        self.roles.iter().map(|r| (r.role.as_str(), &r.now))
    }

    /// The diff as a person reads it, one change per line.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for r in &self.roles {
            out.push(format!("{}: {} → {}", r.role, label(&r.was), label(&r.now)));
        }
        for c in &self.candidates {
            match (&c.was, &c.now) {
                (None, Some(n)) => {
                    out.push(format!("candidate + {} ({})", n.name, candidate_label(n)))
                }
                (Some(o), None) => {
                    out.push(format!("candidate - {} ({})", o.name, candidate_label(o)))
                }
                (Some(o), Some(n)) => out.push(format!(
                    "candidate ~ {}: {} → {}",
                    o.name,
                    candidate_label(o),
                    candidate_label(n)
                )),
                (None, None) => {}
            }
        }
        push_u32_rows(
            &mut out,
            "limits",
            self.limits
                .iter()
                .map(|l| (l.runner.as_str(), l.was, l.now)),
        );
        push_u32_rows(
            &mut out,
            "compaction",
            self.compaction
                .iter()
                .map(|c| (c.role.as_str(), c.was, c.now)),
        );
        for c in &self.checks {
            match (&c.was, &c.now) {
                (None, Some(n)) => out.push(format!("check + {}", check_label(n))),
                (Some(o), None) => out.push(format!("check - {}", check_label(o))),
                (Some(o), Some(n)) => {
                    out.push(format!("check ~ {} → {}", check_label(o), check_label(n)))
                }
                (None, None) => {}
            }
        }
        for f in &self.fields {
            out.push(format!("{} {} → {}", f.field, f.was, f.now));
        }
        out
    }
}

/// `<runner>/<model>[/<effort>] (<profile>)`.
pub fn label(actor: &ActorIdentity) -> String {
    format!(
        "{} ({})",
        crate::recast::identity_text(actor),
        actor.permission_profile
    )
}

fn candidate_label(c: &Candidate) -> String {
    let mut out = label(&c.actor());
    if let Some(tier) = c.tier {
        out.push_str(&format!(", tier {tier}"));
    }
    if c.long_job {
        out.push_str(", long_job");
    }
    out
}

fn check_label(c: &CheckDecl) -> String {
    let run = if c.run.chars().any(char::is_whitespace) {
        format!("`{}`", c.run)
    } else {
        c.run.clone()
    };
    match (&c.expect, c.min_matches) {
        (Some(pat), Some(min)) if min != 1 => {
            format!("{} {run} ({}s, expect {pat} x{min})", c.name, c.timeout_s)
        }
        (Some(pat), _) => format!("{} {run} ({}s, expect {pat})", c.name, c.timeout_s),
        (None, _) => format!("{} {run} ({}s)", c.name, c.timeout_s),
    }
}

/// The diff from `old` to `new`, in role, candidate, limit, check,
/// scalar order.
pub fn diff(old: &CastSettings, new: &CastSettings) -> CastDiff {
    let mut d = CastDiff::default();
    for (role, was, now) in [
        ("producer", &old.roles.producer, &new.roles.producer),
        ("director", &old.roles.director, &new.roles.director),
        ("writer", &old.roles.writer, &new.roles.writer),
    ] {
        if was != now {
            d.roles.push(IdentityRow {
                role: role.into(),
                was: was.clone(),
                now: now.clone(),
            });
        }
    }
    match (&old.roles.supervisor, &new.roles.supervisor) {
        (Some(o), Some(n)) if o.actor() != n.actor() => d.roles.push(IdentityRow {
            role: "supervisor".into(),
            was: o.actor().clone(),
            now: n.actor().clone(),
        }),
        (o, n) if o.is_some() != n.is_some() => d.fields.push(ValueRow {
            field: "supervisor".into(),
            was: o
                .as_ref()
                .map(|s| label(s.actor()))
                .unwrap_or_else(|| "none".into()),
            now: n
                .as_ref()
                .map(|s| label(s.actor()))
                .unwrap_or_else(|| "none".into()),
        }),
        _ => {}
    }
    if old.roles.supervisor.as_ref().map(|s| s.consult_cap)
        != new.roles.supervisor.as_ref().map(|s| s.consult_cap)
    {
        d.fields.push(ValueRow {
            field: "supervisor.consult_cap".into(),
            was: old
                .roles
                .supervisor
                .as_ref()
                .map(|s| s.consult_cap.to_string())
                .unwrap_or_else(|| "none".into()),
            now: new
                .roles
                .supervisor
                .as_ref()
                .map(|s| s.consult_cap.to_string())
                .unwrap_or_else(|| "none".into()),
        });
    }
    if old.roles.supervisor.as_ref().map(|s| s.review)
        != new.roles.supervisor.as_ref().map(|s| s.review)
    {
        d.fields.push(ValueRow {
            field: "supervisor.review".into(),
            was: old
                .roles
                .supervisor
                .as_ref()
                .map(|s| s.review.to_string())
                .unwrap_or_else(|| "none".into()),
            now: new
                .roles
                .supervisor
                .as_ref()
                .map(|s| s.review.to_string())
                .unwrap_or_else(|| "none".into()),
        });
    }
    d.candidates = candidates(old, new);
    d.limits = limits(old, new);
    d.compaction = compaction(old, new);
    d.checks = checks(old, new);
    // The supervisor rows above are fields too: extend, never replace.
    d.fields.extend(fields(old, new));
    d
}

fn candidates(old: &CastSettings, new: &CastSettings) -> Vec<CandidateRow> {
    let was: BTreeMap<&str, &Candidate> = old
        .candidates
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let now: BTreeMap<&str, &Candidate> = new
        .candidates
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let mut names: Vec<&str> = was.keys().chain(now.keys()).copied().collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .filter(|name| was.get(name) != now.get(name))
        .map(|name| CandidateRow {
            name: name.into(),
            was: was.get(name).map(|c| (*c).clone()),
            now: now.get(name).map(|c| (*c).clone()),
        })
        .collect()
}

fn push_u32_rows<'a>(
    out: &mut Vec<String>,
    prefix: &str,
    rows: impl Iterator<Item = (&'a str, Option<u32>, Option<u32>)>,
) {
    for (key, was, now) in rows {
        match (was, now) {
            (None, Some(n)) => out.push(format!("{prefix} + {key} {n}")),
            (Some(o), None) => out.push(format!("{prefix} - {key} {o}")),
            (Some(o), Some(n)) => out.push(format!("{prefix} {key} {o} → {n}")),
            (None, None) => {}
        }
    }
}

fn diff_u32_map<T>(
    old: &BTreeMap<String, u32>,
    new: &BTreeMap<String, u32>,
    build: impl Fn(String, Option<u32>, Option<u32>) -> T,
) -> Vec<T> {
    let mut keys: Vec<&str> = old.keys().chain(new.keys()).map(String::as_str).collect();
    keys.sort_unstable();
    keys.dedup();
    keys.into_iter()
        .filter_map(|key| {
            let (was, now) = (old.get(key).copied(), new.get(key).copied());
            (was != now).then(|| build(key.into(), was, now))
        })
        .collect()
}

fn limits(old: &CastSettings, new: &CastSettings) -> Vec<LimitRow> {
    diff_u32_map(&old.limits, &new.limits, |runner, was, now| LimitRow {
        runner,
        was,
        now,
    })
}

fn compaction(old: &CastSettings, new: &CastSettings) -> Vec<CompactionRow> {
    diff_u32_map(&old.compaction, &new.compaction, |role, was, now| {
        CompactionRow { role, was, now }
    })
}

fn checks(old: &CastSettings, new: &CastSettings) -> Vec<CheckRow> {
    let was: BTreeMap<&str, &CheckDecl> = old.checks.iter().map(|c| (c.name.as_str(), c)).collect();
    let now: BTreeMap<&str, &CheckDecl> = new.checks.iter().map(|c| (c.name.as_str(), c)).collect();
    let mut names: Vec<&str> = was.keys().chain(now.keys()).copied().collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .filter(|name| match (was.get(name), now.get(name)) {
            (Some(a), Some(b)) => !a.same_spec(b),
            _ => true,
        })
        .map(|name| CheckRow {
            name: name.into(),
            was: was.get(name).map(|c| (*c).clone()),
            now: now.get(name).map(|c| (*c).clone()),
        })
        .collect()
}

fn fields(old: &CastSettings, new: &CastSettings) -> Vec<ValueRow> {
    let mut out = Vec::new();
    let mut row = |field: &str, was: String, now: String| {
        if was != now {
            out.push(ValueRow {
                field: field.into(),
                was,
                now,
            });
        }
    };
    row(
        "rework_cap",
        old.rework_cap.to_string(),
        new.rework_cap.to_string(),
    );
    row(
        "stall_limit_s",
        old.stall_limit_s.to_string(),
        new.stall_limit_s.to_string(),
    );
    row(
        "nudge_after_s",
        old.nudge_after_s.to_string(),
        new.nudge_after_s.to_string(),
    );
    row(
        "escalate_after_s",
        old.escalate_after_s.to_string(),
        new.escalate_after_s.to_string(),
    );
    let budget = |s: &CastSettings| match s.task_budget_s {
        Some(v) => v.to_string(),
        None => "none".into(),
    };
    row("task_budget_s", budget(old), budget(new));
    let check_timeout = |s: &CastSettings| match s.check_timeout_s {
        Some(v) => v.to_string(),
        None => "none".into(),
    };
    row("check_timeout_s", check_timeout(old), check_timeout(new));
    row(
        "verify_auto_allow",
        old.verify_auto_allow.to_string(),
        new.verify_auto_allow.to_string(),
    );
    row(
        "readonly_roots",
        list(&old.readonly_roots),
        list(&new.readonly_roots),
    );
    row(
        "protected_paths",
        list(&old.protected_paths),
        list(&new.protected_paths),
    );
    let ev_budget = |s: &CastSettings| match s.evidence_budget_per_req {
        Some(v) => v.to_string(),
        None => "none".into(),
    };
    row("evidence_budget_per_req", ev_budget(old), ev_budget(new));
    row(
        "max_actors",
        old.max_actors.to_string(),
        new.max_actors.to_string(),
    );
    row(
        "idle.park_after_s",
        old.park_after_s.to_string(),
        new.park_after_s.to_string(),
    );
    row(
        "design_gate",
        old.design_gate.to_string(),
        new.design_gate.to_string(),
    );
    row("check_env", list(&old.check_env), list(&new.check_env));
    row(
        "push.protected_branches",
        list(&old.push.protected_branches),
        list(&new.push.protected_branches),
    );
    row(
        "push.protect_tags",
        old.push.protect_tags.to_string(),
        new.push.protect_tags.to_string(),
    );
    row(
        "push.protect_default_branch",
        old.push.protect_default_branch.to_string(),
        new.push.protect_default_branch.to_string(),
    );
    out
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".into()
    } else {
        items.join(", ")
    }
}
