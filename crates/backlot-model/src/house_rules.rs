//! Pure data model, safety checks, size caps, prompt rendering, and
//! change-diff helpers for operator-approved house rules.
//!
//! Store layout on disk (`<state_dir>/house-rules/`) lives in
//! `backlot-stage::house_rule`; `backlot-model` holds zero I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::event::StudioKind;

/// Maximum UTF-8 character count of a single rule's `text` or `why`.
pub const MAX_RULE_CHARS: usize = 600;
/// Maximum UTF-8 byte length of a single rule's `text` or `why`.
pub const MAX_RULE_BYTES: usize = 2400;
/// Maximum number of enabled house rules allowed in a store at once.
pub const MAX_ENABLED_RULES: usize = 20;
/// Maximum UTF-8 byte length of the rendered `## House rules` section
/// for any single `(role, studio_kind)` pair.
pub const MAX_ROLE_PROMPT_BYTES: usize = 4096;

/// Valid target roles for house rules.
pub const VALID_ROLES: [&str; 6] = [
    "producer",
    "director",
    "writer",
    "actor",
    "supervisor",
    "hollywood",
];

const ALL_KIND_SLOTS: [Option<StudioKind>; 5] = [
    None,
    Some(StudioKind::Fix),
    Some(StudioKind::Feature),
    Some(StudioKind::Investigate),
    Some(StudioKind::Review),
];

/// Card operation for `CardAction::HouseRule`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HouseRuleOp {
    Add,
    Update,
    Retire,
}

impl HouseRuleOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Update => "update",
            Self::Retire => "retire",
        }
    }
}

impl std::fmt::Display for HouseRuleOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Persisted representation of one rule in `<state_dir>/house-rules/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseRuleRecord {
    pub id: String,
    pub roles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<StudioKind>>,
    pub enabled: bool,
    pub revision: u64,
    pub approved_at_ms: u64,
    pub text: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_seq: Option<u64>,
}

/// Role + optional studio-kind scope of a house rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleScope {
    pub roles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<StudioKind>>,
}

/// Kind of mutation recorded in `<state_dir>/house-rules/.meta.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Updated,
    Retired,
    Enabled,
    Disabled,
    Removed,
}

/// One change entry in `.meta.json` used for per-role prompt effective
/// revisions and live-role incremental diffs across ticks/restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseRuleChange {
    pub revision: u64,
    pub id: String,
    pub kind: ChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_scope: Option<RuleScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_scope: Option<RuleScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_seq: Option<u64>,
}

/// Store-wide revision and change log in `.meta.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseRuleStoreMeta {
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<HouseRuleChange>,
}

/// Changes to deliver to a live role whose active rule set changed since `since_rev`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HouseRuleDiff {
    pub revision: u64,
    /// `(id, text)` pairs for rules added or modified for this role, sorted by `id`.
    pub changed: Vec<(String, String)>,
    /// Rule ids that no longer apply to this role, sorted by `id`.
    pub retired: Vec<String>,
}

/// Map a ledger role key (e.g. `"actor-t1-c1"`, `"supervisor-audit-..."`) to
/// its canonical house-rule role scope.
pub fn role_scope_for(role: &str) -> &str {
    if role == "actor" || role.starts_with("actor-") {
        "actor"
    } else if role == "supervisor" || role.starts_with("supervisor-") {
        "supervisor"
    } else {
        role
    }
}

impl RuleScope {
    /// True when this scope applies to `(role, studio_kind)`.
    pub fn matches(&self, role: &str, kind: Option<StudioKind>) -> bool {
        let scoped_role = role_scope_for(role);
        if !self.roles.iter().any(|r| r == scoped_role) {
            return false;
        }
        match &self.kinds {
            None => true,
            Some(ks) => kind.is_some_and(|k| ks.contains(&k)),
        }
    }
}

impl HouseRuleRecord {
    pub fn scope(&self) -> RuleScope {
        RuleScope {
            roles: self.roles.clone(),
            kinds: self.kinds.clone(),
        }
    }

    pub fn matches(&self, role: &str, kind: Option<StudioKind>) -> bool {
        self.enabled && self.scope().matches(role, kind)
    }
}

/// Validate role list (non-empty, known roles, no duplicates).
pub fn validate_roles(roles: &[String]) -> Result<(), String> {
    if roles.is_empty() {
        return Err("house rule requires at least one --roles entry".into());
    }
    let mut seen = BTreeSet::new();
    for role in roles {
        if !VALID_ROLES.contains(&role.as_str()) {
            return Err(format!(
                "unknown house-rule role '{role}' (expected one of {})",
                VALID_ROLES.join(", ")
            ));
        }
        if !seen.insert(role.as_str()) {
            return Err(format!("duplicate house-rule role '{role}'"));
        }
    }
    Ok(())
}

/// Validate optional studio-kind filter (non-empty when `Some`, no duplicates).
pub fn validate_kinds(kinds: Option<&[StudioKind]>) -> Result<(), String> {
    let Some(ks) = kinds else {
        return Ok(());
    };
    if ks.is_empty() {
        return Err("house rule --kinds must not be empty when specified".into());
    }
    let mut seen = BTreeSet::new();
    for k in ks {
        if !seen.insert(*k) {
            return Err(format!("duplicate house-rule kind '{k}'"));
        }
    }
    Ok(())
}

/// Validate rule `text`: non-empty, <= 600 chars, no secrets, DSNs, headings,
/// HTML comments, or control chars.
pub fn check_text_safe(text: &str) -> Result<(), String> {
    crate::repo_notes::check_text_safe_with(
        "house rule text",
        text,
        Some(MAX_RULE_CHARS),
        Some(MAX_RULE_BYTES),
    )
}

/// Validate rule `why`: non-empty, <= 600 chars, no secrets/DSNs/markers.
pub fn check_why_safe(why: &str) -> Result<(), String> {
    crate::repo_notes::check_text_safe_with(
        "house rule why",
        why,
        Some(MAX_RULE_CHARS),
        Some(MAX_RULE_BYTES),
    )
}

/// Enforce global enabled-rule count cap and per-`(role, kind)` prompt byte cap.
pub fn check_store_caps(enabled_rules: &[HouseRuleRecord], revision: u64) -> Result<(), String> {
    let enabled: Vec<&HouseRuleRecord> = enabled_rules.iter().filter(|r| r.enabled).collect();
    if enabled.len() > MAX_ENABLED_RULES {
        return Err(format!(
            "house rules cap exceeded: {} enabled rules exceed limit of {MAX_ENABLED_RULES}",
            enabled.len()
        ));
    }
    for role in VALID_ROLES {
        let kinds_to_check: &[Option<StudioKind>] = if role == "hollywood" {
            &[None]
        } else {
            &ALL_KIND_SLOTS
        };
        for &kind in kinds_to_check {
            let matched = matching_rules(enabled_rules, role, kind);
            let rendered = format_prompt_section(&matched, revision);
            if rendered.len() > MAX_ROLE_PROMPT_BYTES {
                let kind_label = kind.map_or("any kind", StudioKind::as_str);
                return Err(format!(
                    "house rules prompt cap exceeded for role '{role}' ({kind_label}): {} bytes exceed limit of {MAX_ROLE_PROMPT_BYTES} bytes",
                    rendered.len()
                ));
            }
        }
    }
    Ok(())
}

/// Enabled rules matching `(role, kind)`, sorted deterministically by `id`.
pub fn matching_rules<'a>(
    rules: &'a [HouseRuleRecord],
    role: &str,
    kind: Option<StudioKind>,
) -> Vec<&'a HouseRuleRecord> {
    let mut matched: Vec<&HouseRuleRecord> =
        rules.iter().filter(|r| r.matches(role, kind)).collect();
    matched.sort_by(|a, b| a.id.cmp(&b.id));
    matched
}

fn format_rule_bullet(id: &str, text: &str) -> String {
    let trimmed = text.trim();
    let mut lines = trimmed.lines();
    let first = lines.next().unwrap_or("");
    let mut out = format!("- `{id}`: {first}");
    for line in lines {
        out.push_str("\n  ");
        out.push_str(line);
    }
    out
}

/// Format the `## House rules (revision N)` prompt section, or empty string when
/// `rules` is empty.
pub fn format_prompt_section(rules: &[&HouseRuleRecord], revision: u64) -> String {
    if rules.is_empty() {
        return String::new();
    }
    let mut out = format!("## House rules (revision {revision})\n\n");
    for rule in rules {
        out.push_str(&format_rule_bullet(&rule.id, &rule.text));
        out.push('\n');
    }
    out
}

fn change_affects_scope(change: &HouseRuleChange, role: &str, kind: Option<StudioKind>) -> bool {
    let was = change
        .prev_scope
        .as_ref()
        .is_some_and(|s| s.matches(role, kind));
    let now = change
        .new_scope
        .as_ref()
        .is_some_and(|s| s.matches(role, kind));
    was != now || (was && now && change.prev_text != change.text)
}

/// Latest revision at which `(role, kind)`'s matching rule set changed.
pub fn effective_revision(
    meta: &HouseRuleStoreMeta,
    rules: &[HouseRuleRecord],
    role: &str,
    kind: Option<StudioKind>,
) -> u64 {
    let matched = matching_rules(rules, role, kind);
    if matched.is_empty() {
        return 0;
    }
    let from_changes = meta
        .changes
        .iter()
        .filter(|c| change_affects_scope(c, role, kind))
        .map(|c| c.revision)
        .max()
        .unwrap_or(0);
    if from_changes > 0 {
        from_changes
    } else {
        matched.iter().map(|r| r.revision).max().unwrap_or(0)
    }
}

/// Compute net rule-set changes for `(role, kind)` since `since_rev`.
pub fn live_role_diff(
    meta: &HouseRuleStoreMeta,
    current_rules: &[HouseRuleRecord],
    role: &str,
    kind: Option<StudioKind>,
    since_rev: u64,
) -> Option<HouseRuleDiff> {
    if meta.revision <= since_rev {
        return None;
    }
    let mut first_by_id: BTreeMap<&str, &HouseRuleChange> = BTreeMap::new();
    for change in meta.changes.iter().filter(|c| c.revision > since_rev) {
        first_by_id.entry(change.id.as_str()).or_insert(change);
    }
    if first_by_id.is_empty() {
        return None;
    }
    let mut changed = Vec::new();
    let mut retired = Vec::new();
    for (id, first) in first_by_id {
        let was_matching = first
            .prev_scope
            .as_ref()
            .is_some_and(|s| s.matches(role, kind));
        let cur = current_rules
            .iter()
            .find(|r| r.id == id && r.matches(role, kind));
        match (was_matching, cur) {
            (false, Some(r)) => changed.push((r.id.clone(), r.text.clone())),
            (true, None) => retired.push(id.to_string()),
            (true, Some(r)) => {
                if first.prev_text.as_deref() != Some(r.text.as_str()) {
                    changed.push((r.id.clone(), r.text.clone()));
                }
            }
            (false, None) => {}
        }
    }
    if changed.is_empty() && retired.is_empty() {
        return None;
    }
    Some(HouseRuleDiff {
        revision: meta.revision,
        changed,
        retired,
    })
}

/// Format a live-role house-rule update message body.
pub fn format_live_notice(diff: &HouseRuleDiff) -> String {
    let mut out = format!("House rules changed (revision {}):", diff.revision);
    for (id, text) in &diff.changed {
        out.push('\n');
        out.push_str(&format_rule_bullet(id, text));
    }
    for id in &diff.retired {
        out.push('\n');
        out.push_str(&format!("- `{id}` (retired)"));
    }
    out
}
