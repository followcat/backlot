//! Per-role compaction thresholds (`[compaction]` in cast.toml and
//! `[hollywood] compact_tokens` in config.toml).
//!
//! Built-in defaults are documented here once and shared between model
//! validation, cast rendering, and stage runner launch plans:
//!
//! | role | tokens |
//! |---|---|
//! | `actor` | 160000 |
//! | `writer` | 120000 |
//! | `supervisor` | 120000 |
//! | `director` | 150000 |
//! | `producer` | 150000 |
//! | `hollywood` | 220000 |
//!
//! Lowering a role's threshold shrinks the per-resume replay upper bound in
//! proportion to the threshold, at the cost of earlier and more frequent
//! compaction and some summarized detail. `actor` and `hollywood` keep their
//! previous defaults.

use std::collections::BTreeMap;

use crate::caps::{self, CompactionControl};
use crate::cast::CastSettings;
use crate::event::{Candidate, RoleConfigs};
use crate::refusal::Refusal;
use crate::state::actor_task;

/// Minimum allowed compaction threshold in tokens.
pub const MIN_COMPACT_TOKENS: u32 = 64_000;
/// Maximum allowed compaction threshold in tokens.
pub const MAX_COMPACT_TOKENS: u32 = 1_000_000;

/// Built-in default compaction thresholds in tokens per role kind.
pub const DEFAULT_ACTOR_TOKENS: u32 = 160_000;
pub const DEFAULT_WRITER_TOKENS: u32 = 120_000;
pub const DEFAULT_SUPERVISOR_TOKENS: u32 = 120_000;
pub const DEFAULT_DIRECTOR_TOKENS: u32 = 150_000;
pub const DEFAULT_PRODUCER_TOKENS: u32 = 150_000;
pub const DEFAULT_HOLLYWOOD_TOKENS: u32 = 220_000;

/// Valid `[compaction]` keys in a studio cast file.
pub const ROLE_KINDS: &[&str] = &["actor", "writer", "supervisor", "director", "producer"];

/// Whether `kind` is one of the five cast `[compaction]` role kinds.
pub fn is_valid_role_kind(kind: &str) -> bool {
    ROLE_KINDS.contains(&kind)
}

/// Whether `tokens` sits within [`MIN_COMPACT_TOKENS`]`..=`[`MAX_COMPACT_TOKENS`].
pub fn validate_tokens(tokens: u32) -> bool {
    (MIN_COMPACT_TOKENS..=MAX_COMPACT_TOKENS).contains(&tokens)
}

/// Validate a `[compaction]` map from a cast file or event.
pub fn validate_map(compaction: &BTreeMap<String, u32>) -> Result<(), Refusal> {
    for (kind, tokens) in compaction {
        if !is_valid_role_kind(kind) {
            return Err(Refusal::CastBadCompactionKind { kind: kind.clone() });
        }
        if !validate_tokens(*tokens) {
            return Err(Refusal::CastBadCompactionValue {
                kind: kind.clone(),
                tokens: *tokens,
            });
        }
    }
    Ok(())
}

/// Built-in default threshold for a cast role kind (`actor`, `writer`,
/// `supervisor`, `director`, `producer`) or `"hollywood"`.
pub fn default_tokens_for_kind(kind: &str) -> Option<u32> {
    match kind {
        "actor" => Some(DEFAULT_ACTOR_TOKENS),
        "writer" => Some(DEFAULT_WRITER_TOKENS),
        "supervisor" => Some(DEFAULT_SUPERVISOR_TOKENS),
        "director" => Some(DEFAULT_DIRECTOR_TOKENS),
        "producer" => Some(DEFAULT_PRODUCER_TOKENS),
        "hollywood" => Some(DEFAULT_HOLLYWOOD_TOKENS),
        _ => None,
    }
}

/// Map a ledger role key (`actor-<task>-c<n>`, `writer`, `supervisor`,
/// `director`, `producer`, `hollywood`) to its compaction kind.
pub fn role_kind(role_key: &str) -> &str {
    if actor_task(role_key).is_some() || role_key.starts_with("actor-") {
        "actor"
    } else {
        role_key
    }
}

/// Explicit cast threshold for `role_key`, if `[compaction]` sets its kind.
pub fn explicit_for_role(compaction: &BTreeMap<String, u32>, role_key: &str) -> Option<u32> {
    compaction.get(role_kind(role_key)).copied()
}

/// Built-in default threshold for `role_key` (falling back to
/// [`DEFAULT_DIRECTOR_TOKENS`] for unknown synthetic test role keys).
pub fn default_for_role(role_key: &str) -> u32 {
    default_tokens_for_kind(role_kind(role_key)).unwrap_or(DEFAULT_DIRECTOR_TOKENS)
}

/// Effective threshold for `role_key` without `[runner_env]` overrides:
/// the cast value when set, else the built-in default.
pub fn resolve_for_role(compaction: &BTreeMap<String, u32>, role_key: &str) -> u32 {
    explicit_for_role(compaction, role_key).unwrap_or_else(|| default_for_role(role_key))
}

/// Roles of `kind` whose runner has no compaction control.
/// Returned as `"<role> (<runner>)"` labels in cast order.
pub fn unsupported_roles_for_kind(
    roles: &RoleConfigs,
    candidates: &[Candidate],
    kind: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut check = |role_name: &str, runner: &str| {
        if caps::get(runner).is_some_and(|c| c.compaction == CompactionControl::None) {
            out.push(format!("{role_name} ({runner})"));
        }
    };
    match kind {
        "producer" => check("producer", &roles.producer.runner),
        "director" => check("director", &roles.director.runner),
        "writer" => check("writer", &roles.writer.runner),
        "supervisor" => {
            if let Some(sup) = &roles.supervisor {
                check("supervisor", &sup.actor.runner);
            }
        }
        "actor" => {
            for c in candidates {
                check(&c.name, &c.runner);
            }
        }
        _ => {}
    }
    out
}

/// Informational notes for every `[compaction]` entry whose cast roles use a
/// runner with no compaction control (`caps::CompactionControl::None`).
pub fn unsupported_runner_notes(
    roles: &RoleConfigs,
    candidates: &[Candidate],
    compaction: &BTreeMap<String, u32>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (kind, tokens) in compaction {
        let unsupported = unsupported_roles_for_kind(roles, candidates, kind);
        if !unsupported.is_empty() {
            out.push(format!(
                "compaction.{kind} = {tokens} is a no-op on {} (no compaction control)",
                unsupported.join(", ")
            ));
        }
    }
    out
}

/// Convenience wrapper over [`unsupported_runner_notes`] for [`CastSettings`].
pub fn unsupported_runner_notes_for_cast(settings: &CastSettings) -> Vec<String> {
    unsupported_runner_notes(&settings.roles, &settings.candidates, &settings.compaction)
}
