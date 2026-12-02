//! Machine-local operator-approved house rules store under
//! `<state_dir>/house-rules/` (`0700` dir, `0600` files), card execution,
//! prompt rendering helpers, notification tracking, and CLI commands.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::StudioKind;
use backlot_model::hollywood::{CardAction, HOLLYWOOD, HollywoodState};
use backlot_model::house_rules::{
    self, ChangeKind, HouseRuleChange, HouseRuleOp, HouseRuleRecord, HouseRuleStoreMeta,
};
use backlot_model::repo_notes::valid_entry_id;
use backlot_model::state::StudioState;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::args::{Common, HouseRuleCmd};
use crate::cli::{Env, Fail};
use crate::hnotice::HNotice;
use crate::reconcile::{self, LiveTerminal};
use crate::repo_note::{ensure_dir_0700, write_atomic_0600};

pub(crate) const HOUSE_RULES_DIR: &str = "house-rules";
const META_FILE: &str = ".meta.json";
const NOTIFIED_FILE: &str = ".notified.json";

/// Directory storing house-rule JSON files and metadata under `<state_dir>`.
pub(crate) fn rules_dir(base: &Path) -> PathBuf {
    base.join(HOUSE_RULES_DIR)
}

fn meta_path(base: &Path) -> PathBuf {
    rules_dir(base).join(META_FILE)
}

fn check_rule_id(id: &str) -> Result<(), Fail> {
    if !valid_entry_id(id) {
        return Err(Fail::refused(format!(
            "invalid house-rule id '{id}' (expected [a-z0-9_-]{{1,40}})"
        )));
    }
    Ok(())
}

fn rule_path(base: &Path, id: &str) -> Result<PathBuf, Fail> {
    check_rule_id(id)?;
    Ok(rules_dir(base).join(format!("{id}.json")))
}

/// Load `<state_dir>/house-rules/.meta.json` (`Default` if missing).
pub(crate) fn load_meta(base: &Path) -> Result<HouseRuleStoreMeta, Fail> {
    let path = meta_path(base);
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|e| Fail::refused(format!("invalid {}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HouseRuleStoreMeta::default()),
        Err(e) => Err(Fail::refused(format!(
            "cannot read {}: {e}",
            path.display()
        ))),
    }
}

fn save_meta(base: &Path, meta: &HouseRuleStoreMeta) -> Result<(), Fail> {
    let dir = rules_dir(base);
    ensure_dir_0700(&dir)?;
    let mut bytes =
        serde_json::to_vec_pretty(meta).map_err(|e| Fail::refused(format!("encode meta: {e}")))?;
    bytes.push(b'\n');
    write_atomic_0600(&meta_path(base), &bytes)
}

/// Load one rule by id (`Ok(None)` when absent).
pub(crate) fn load_rule(base: &Path, id: &str) -> Result<Option<HouseRuleRecord>, Fail> {
    let path = rule_path(base, id)?;
    match fs::read_to_string(&path) {
        Ok(raw) => {
            let rec: HouseRuleRecord = serde_json::from_str(&raw)
                .map_err(|e| Fail::refused(format!("invalid {}: {e}", path.display())))?;
            Ok(Some(rec))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Fail::refused(format!(
            "cannot read {}: {e}",
            path.display()
        ))),
    }
}

fn save_rule(base: &Path, record: &HouseRuleRecord) -> Result<(), Fail> {
    let path = rule_path(base, &record.id)?;
    let mut bytes = serde_json::to_vec_pretty(record)
        .map_err(|e| Fail::refused(format!("encode rule '{}': {e}", record.id)))?;
    bytes.push(b'\n');
    write_atomic_0600(&path, &bytes)
}

/// List every persisted house rule sorted by `id`.
pub(crate) fn list_rules(base: &Path) -> Result<Vec<HouseRuleRecord>, Fail> {
    let dir = rules_dir(base);
    let rd = match fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Fail::refused(format!("cannot read {}: {e}", dir.display()))),
    };
    let mut rules = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| Fail::refused(format!("read dir: {e}")))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let Some(stem) = name_str.strip_suffix(".json") else {
            continue;
        };
        if !valid_entry_id(stem) {
            continue;
        }
        let raw = fs::read_to_string(entry.path())
            .map_err(|e| Fail::refused(format!("cannot read {}: {e}", entry.path().display())))?;
        let rec: HouseRuleRecord = serde_json::from_str(&raw)
            .map_err(|e| Fail::refused(format!("invalid {}: {e}", entry.path().display())))?;
        rules.push(rec);
    }
    rules.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(rules)
}

/// Current revision recorded on `<id>.json`, if present.
pub(crate) fn rule_revision(base: &Path, id: &str) -> Option<u64> {
    load_rule(base, id).ok().flatten().map(|r| r.revision)
}

fn validate_action_fields(action: &CardAction) -> Result<(), Fail> {
    let CardAction::HouseRule {
        id,
        roles,
        kinds,
        text,
        why,
        ..
    } = action
    else {
        return Err(Fail::refused("not a house-rule action"));
    };
    check_rule_id(id)?;
    house_rules::validate_roles(roles).map_err(Fail::refused)?;
    house_rules::validate_kinds(kinds.as_deref()).map_err(Fail::refused)?;
    house_rules::check_text_safe(text).map_err(Fail::refused)?;
    house_rules::check_why_safe(why).map_err(Fail::refused)?;
    Ok(())
}

/// Resolve an incoming `hollywood propose house-rule` action: infers `Add` vs
/// `Update` when `--op` was omitted, populates full scope/text from the stored
/// rule on `--op retire` when omitted, and runs proposal-time dry-run checks.
pub(crate) fn resolve_propose(
    base: &Path,
    action: CardAction,
    op_explicit: bool,
) -> Result<CardAction, Fail> {
    let CardAction::HouseRule {
        id,
        op,
        mut roles,
        mut kinds,
        mut text,
        why,
    } = action
    else {
        return Ok(action);
    };
    check_rule_id(&id)?;
    let existing = load_rule(base, &id)?;
    let resolved_op = if !op_explicit {
        if existing.is_some() {
            HouseRuleOp::Update
        } else {
            HouseRuleOp::Add
        }
    } else {
        op
    };
    if resolved_op == HouseRuleOp::Retire {
        let Some(cur) = existing.as_ref() else {
            return Err(Fail::refused(format!("house rule '{id}' does not exist")));
        };
        if roles.is_empty() {
            roles = cur.roles.clone();
            if kinds.is_none() {
                kinds = cur.kinds.clone();
            }
        }
        if text.trim().is_empty() {
            text = cur.text.clone();
        }
    }
    let resolved = CardAction::HouseRule {
        id,
        op: resolved_op,
        roles,
        kinds,
        text,
        why,
    };
    dry_run_action(base, &resolved)?;
    Ok(resolved)
}

/// Validate a `CardAction::HouseRule` against current store rules and caps.
pub(crate) fn dry_run_action(base: &Path, action: &CardAction) -> Result<(), Fail> {
    validate_action_fields(action)?;
    let CardAction::HouseRule {
        id,
        op,
        roles,
        kinds,
        text,
        why,
    } = action
    else {
        return Err(Fail::refused("not a house-rule action"));
    };
    let meta = load_meta(base)?;
    let mut rules = list_rules(base)?;
    let idx = rules.iter().position(|r| r.id == *id);
    let next_rev = next_revision(&meta, &rules);
    match op {
        HouseRuleOp::Add => {
            if idx.is_some() {
                return Err(Fail::refused(format!(
                    "house rule '{id}' already exists; propose --op update instead"
                )));
            }
            rules.push(HouseRuleRecord {
                id: id.clone(),
                roles: roles.clone(),
                kinds: kinds.clone(),
                enabled: true,
                revision: next_rev,
                approved_at_ms: 0,
                text: text.clone(),
                why: why.clone(),
                card_seq: None,
            });
            house_rules::check_store_caps(&rules, next_rev).map_err(Fail::refused)?;
        }
        HouseRuleOp::Update => {
            let Some(i) = idx else {
                return Err(Fail::refused(format!("house rule '{id}' does not exist")));
            };
            rules[i].roles = roles.clone();
            rules[i].kinds = kinds.clone();
            rules[i].text = text.clone();
            rules[i].why = why.clone();
            rules[i].revision = next_rev;
            house_rules::check_store_caps(&rules, next_rev).map_err(Fail::refused)?;
        }
        HouseRuleOp::Retire => {
            if idx.is_none() {
                return Err(Fail::refused(format!("house rule '{id}' does not exist")));
            }
        }
    }
    Ok(())
}

fn next_revision(meta: &HouseRuleStoreMeta, rules: &[HouseRuleRecord]) -> u64 {
    let max_rule = rules.iter().map(|r| r.revision).max().unwrap_or(0);
    meta.revision.max(max_rule) + 1
}

/// True if `card_seq` was already persisted to `.meta.json` or any `<id>.json`.
pub(crate) fn has_card_applied(base: &Path, card_seq: u64) -> bool {
    if let Ok(meta) = load_meta(base)
        && meta.changes.iter().any(|c| c.card_seq == Some(card_seq))
    {
        return true;
    }
    list_rules(base)
        .map(|rules| rules.iter().any(|r| r.card_seq == Some(card_seq)))
        .unwrap_or(false)
}

fn active_record(r: Option<&HouseRuleRecord>) -> Option<&HouseRuleRecord> {
    r.filter(|x| x.enabled)
}

fn record_change(
    meta: &mut HouseRuleStoreMeta,
    revision: u64,
    id: &str,
    kind: ChangeKind,
    prev: Option<&HouseRuleRecord>,
    next: Option<&HouseRuleRecord>,
    card_seq: Option<u64>,
) {
    meta.revision = revision;
    meta.changes.push(HouseRuleChange {
        revision,
        id: id.to_string(),
        kind,
        prev_scope: active_record(prev).map(|r| r.scope()),
        new_scope: active_record(next).map(|r| r.scope()),
        prev_text: active_record(prev).map(|r| r.text.clone()),
        text: active_record(next).map(|r| r.text.clone()),
        card_seq,
    });
}

/// Execute one applied `CardAction::HouseRule`. Returns `Ok(false)` when
/// `card_seq` was already recorded (idempotent).
pub(crate) fn apply_card(
    base: &Path,
    card_seq: u64,
    action: &CardAction,
    approved_at_ms: u64,
) -> Result<bool, Fail> {
    if has_card_applied(base, card_seq) {
        return Ok(false);
    }
    validate_action_fields(action)?;
    let CardAction::HouseRule {
        id,
        op,
        roles,
        kinds,
        text,
        why,
    } = action
    else {
        return Err(Fail::refused("not a house-rule card"));
    };
    let mut meta = load_meta(base)?;
    let mut rules = list_rules(base)?;
    let next_rev = next_revision(&meta, &rules);
    let idx = rules.iter().position(|r| r.id == *id);

    match op {
        HouseRuleOp::Add => {
            if idx.is_some() {
                return Err(Fail::refused(format!("house rule '{id}' already exists")));
            }
            let rec = HouseRuleRecord {
                id: id.clone(),
                roles: roles.clone(),
                kinds: kinds.clone(),
                enabled: true,
                revision: next_rev,
                approved_at_ms,
                text: text.clone(),
                why: why.clone(),
                card_seq: Some(card_seq),
            };
            rules.push(rec.clone());
            house_rules::check_store_caps(&rules, next_rev).map_err(Fail::refused)?;
            save_rule(base, &rec)?;
            record_change(
                &mut meta,
                next_rev,
                id,
                ChangeKind::Added,
                None,
                Some(&rec),
                Some(card_seq),
            );
            save_meta(base, &meta)?;
        }
        HouseRuleOp::Update => {
            let Some(i) = idx else {
                return Err(Fail::refused(format!("house rule '{id}' does not exist")));
            };
            let prev = rules[i].clone();
            let rec = HouseRuleRecord {
                id: id.clone(),
                roles: roles.clone(),
                kinds: kinds.clone(),
                enabled: prev.enabled,
                revision: next_rev,
                approved_at_ms,
                text: text.clone(),
                why: why.clone(),
                card_seq: Some(card_seq),
            };
            rules[i] = rec.clone();
            house_rules::check_store_caps(&rules, next_rev).map_err(Fail::refused)?;
            save_rule(base, &rec)?;
            record_change(
                &mut meta,
                next_rev,
                id,
                ChangeKind::Updated,
                Some(&prev),
                Some(&rec),
                Some(card_seq),
            );
            save_meta(base, &meta)?;
        }
        HouseRuleOp::Retire => {
            let Some(i) = idx else {
                return Err(Fail::refused(format!("house rule '{id}' does not exist")));
            };
            let prev = rules.remove(i);
            record_change(
                &mut meta,
                next_rev,
                id,
                ChangeKind::Retired,
                Some(&prev),
                None,
                Some(card_seq),
            );
            save_meta(base, &meta)?;
            let path = rule_path(base, id)?;
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(Fail::refused(format!(
                        "cannot remove {}: {e}",
                        path.display()
                    )));
                }
            }
        }
    }
    Ok(true)
}

/// Disable one stored house rule (`enabled: false`), bumping store revision.
pub(crate) fn disable_rule(base: &Path, id: &str) -> Result<HouseRuleRecord, Fail> {
    check_rule_id(id)?;
    let mut meta = load_meta(base)?;
    let rules = list_rules(base)?;
    let Some(prev) = rules.iter().find(|r| r.id == id).cloned() else {
        return Err(Fail::refused(format!("no house rule '{id}'")));
    };
    if !prev.enabled {
        return Err(Fail::refused(format!(
            "house rule '{id}' is already disabled"
        )));
    }
    let next_rev = next_revision(&meta, &rules);
    let mut rec = prev.clone();
    rec.enabled = false;
    rec.revision = next_rev;
    save_rule(base, &rec)?;
    record_change(
        &mut meta,
        next_rev,
        id,
        ChangeKind::Disabled,
        Some(&prev),
        Some(&rec),
        None,
    );
    save_meta(base, &meta)?;
    Ok(rec)
}

/// Re-enable one stored house rule (`enabled: true`), enforcing store caps.
pub(crate) fn enable_rule(
    base: &Path,
    id: &str,
    approved_at_ms: u64,
) -> Result<HouseRuleRecord, Fail> {
    check_rule_id(id)?;
    let mut meta = load_meta(base)?;
    let mut rules = list_rules(base)?;
    let Some(i) = rules.iter().position(|r| r.id == id) else {
        return Err(Fail::refused(format!("no house rule '{id}'")));
    };
    if rules[i].enabled {
        return Err(Fail::refused(format!(
            "house rule '{id}' is already enabled"
        )));
    }
    let prev = rules[i].clone();
    let next_rev = next_revision(&meta, &rules);
    rules[i].enabled = true;
    rules[i].revision = next_rev;
    rules[i].approved_at_ms = approved_at_ms;
    let rec = rules[i].clone();
    house_rules::check_store_caps(&rules, next_rev).map_err(Fail::refused)?;
    save_rule(base, &rec)?;
    record_change(
        &mut meta,
        next_rev,
        id,
        ChangeKind::Enabled,
        Some(&prev),
        Some(&rec),
        None,
    );
    save_meta(base, &meta)?;
    Ok(rec)
}

/// Permanently remove one stored house rule file, bumping store revision.
pub(crate) fn remove_rule(base: &Path, id: &str) -> Result<HouseRuleRecord, Fail> {
    check_rule_id(id)?;
    let mut meta = load_meta(base)?;
    let rules = list_rules(base)?;
    let Some(prev) = rules.iter().find(|r| r.id == id).cloned() else {
        return Err(Fail::refused(format!("no house rule '{id}'")));
    };
    let next_rev = next_revision(&meta, &rules);
    record_change(
        &mut meta,
        next_rev,
        id,
        ChangeKind::Removed,
        Some(&prev),
        None,
        None,
    );
    save_meta(base, &meta)?;
    let path = rule_path(base, id)?;
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(Fail::refused(format!(
                "cannot remove {}: {e}",
                path.display()
            )));
        }
    }
    Ok(prev)
}

fn format_kinds(kinds: &Option<Vec<backlot_model::event::StudioKind>>) -> String {
    match kinds {
        None => "all".into(),
        Some(ks) => ks.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(","),
    }
}

/// Handle `backlot house-rule list|show|disable|enable|remove`.
pub(crate) fn cli(common: &Common, cmd: HouseRuleCmd, env: &Env) -> Result<String, Fail> {
    let base = crate::hwood::base_of(common, env)?;
    match cmd {
        HouseRuleCmd::List { json } => {
            let meta = load_meta(&base)?;
            let rules = list_rules(&base)?;
            if json {
                return serde_json::to_string_pretty(&json!({
                    "revision": meta.revision,
                    "rules": rules,
                }))
                .map_err(|e| Fail::refused(format!("encode house rules: {e}")));
            }
            if rules.is_empty() {
                return Ok(format!("house rules (revision {}): (none)", meta.revision));
            }
            let mut out = format!("house rules (revision {}):", meta.revision);
            for r in rules {
                let state = if r.enabled { "enabled" } else { "disabled" };
                let _ = write!(
                    out,
                    "\n- {} [{state}] rev {} roles={} kinds={}\n  {}\n  why: {}",
                    r.id,
                    r.revision,
                    r.roles.join(","),
                    format_kinds(&r.kinds),
                    r.text,
                    r.why,
                );
            }
            Ok(out)
        }
        HouseRuleCmd::Show { id, json } => {
            let Some(rule) = load_rule(&base, &id)? else {
                return Err(Fail::refused(format!("no house rule '{id}'")));
            };
            if json {
                return serde_json::to_string_pretty(&rule)
                    .map_err(|e| Fail::refused(format!("encode house rule: {e}")));
            }
            Ok(format!(
                "id: {}\nenabled: {}\nrevision: {}\napproved_at_ms: {}\nroles: {}\nkinds: {}\ntext: {}\nwhy: {}",
                rule.id,
                rule.enabled,
                rule.revision,
                rule.approved_at_ms,
                rule.roles.join(","),
                format_kinds(&rule.kinds),
                rule.text,
                rule.why
            ))
        }
        HouseRuleCmd::Disable { id } => {
            let rec = disable_rule(&base, &id)?;
            Ok(format!(
                "disabled house rule '{}' (revision {})",
                rec.id, rec.revision
            ))
        }
        HouseRuleCmd::Enable { id } => {
            let rec = enable_rule(&base, &id, crate::store::now_ms())?;
            Ok(format!(
                "enabled house rule '{}' (revision {})",
                rec.id, rec.revision
            ))
        }
        HouseRuleCmd::Remove { id } => {
            let _ = remove_rule(&base, &id)?;
            let meta = load_meta(&base)?;
            Ok(format!(
                "removed house rule '{id}' (revision {})",
                meta.revision
            ))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct NotifiedState {
    #[serde(default)]
    studios: BTreeMap<String, BTreeMap<String, u64>>,
    #[serde(default)]
    hollywood: u64,
}

fn notified_path(base: &Path) -> PathBuf {
    rules_dir(base).join(NOTIFIED_FILE)
}

fn load_notified(base: &Path) -> Result<NotifiedState, Fail> {
    let path = notified_path(base);
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|e| Fail::refused(format!("invalid {}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(NotifiedState::default()),
        Err(e) => Err(Fail::refused(format!(
            "cannot read {}: {e}",
            path.display()
        ))),
    }
}

fn save_notified(base: &Path, state: &NotifiedState) -> Result<(), Fail> {
    let dir = rules_dir(base);
    ensure_dir_0700(&dir)?;
    let mut bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| Fail::refused(format!("encode notified: {e}")))?;
    bytes.push(b'\n');
    write_atomic_0600(&notified_path(base), &bytes)
}

/// Current store-wide house-rules revision (`0` if empty/missing).
pub(crate) fn store_revision(base: &Path) -> u64 {
    load_meta(base).map(|m| m.revision).unwrap_or(0)
}

/// Render `(## House rules section, current_store_revision)` for `(role, kind)`.
pub(crate) fn prompt_section(
    base: &Path,
    role: &str,
    kind: Option<StudioKind>,
) -> Result<(String, u64), Fail> {
    let meta = load_meta(base)?;
    let rules = list_rules(base)?;
    let matched = house_rules::matching_rules(&rules, role, kind);
    let eff_rev = house_rules::effective_revision(&meta, &rules, role, kind);
    Ok((
        house_rules::format_prompt_section(&matched, eff_rev),
        meta.revision,
    ))
}

/// Record the house-rules revision a studio role has seen (launch or live delivery).
pub(crate) fn record_studio_role_revision(
    base: &Path,
    studio: &str,
    role: &str,
    rev: u64,
) -> Result<(), Fail> {
    let mut notified = load_notified(base)?;
    let entry = notified
        .studios
        .entry(studio.to_string())
        .or_default()
        .entry(role.to_string())
        .or_insert(0);
    if *entry < rev || (rev == 0 && *entry == 0) {
        *entry = rev;
        save_notified(base, &notified)?;
    }
    Ok(())
}

/// Record the house-rules revision Hollywood has seen (launch or live delivery).
pub(crate) fn record_hollywood_revision(base: &Path, rev: u64) -> Result<(), Fail> {
    let mut notified = load_notified(base)?;
    if notified.hollywood < rev {
        notified.hollywood = rev;
        save_notified(base, &notified)?;
    }
    Ok(())
}

/// Pending house-rule notice for one live studio role whose matching rule set changed.
pub(crate) struct OwedStudioNotice {
    pub role: String,
    pub revision: u64,
    pub dest: String,
    pub body: String,
}

/// Compute owed live-role house-rule notifications for `studio`.
pub(crate) fn owed_studio_notices(
    base: &Path,
    studio: &str,
    state: &StudioState,
    live: &[LiveTerminal],
) -> Result<Vec<OwedStudioNotice>, Fail> {
    if state.finished.is_some() {
        return Ok(Vec::new());
    }
    let meta = load_meta(base)?;
    if meta.revision == 0 || meta.changes.is_empty() {
        return Ok(Vec::new());
    }
    let rules = list_rules(base)?;
    let kind = state.kind;
    let notified = load_notified(base)?;
    let mut out = Vec::new();
    for (role_name, role_state) in &state.roles {
        if !role_state.live {
            continue;
        }
        let Some(term_name) = reconcile::terminal_name(studio, role_name) else {
            continue;
        };
        if !live.iter().any(|t| t.name == term_name) {
            continue;
        }
        let since_rev = notified
            .studios
            .get(studio)
            .and_then(|m| m.get(role_name))
            .copied()
            .unwrap_or(0);
        let Some(diff) = house_rules::live_role_diff(&meta, &rules, role_name, kind, since_rev)
        else {
            continue;
        };
        let dest = format!("messages/house-rules-rev{}-{role_name}.md", diff.revision);
        let already_queued = state.messages.iter().any(|m| {
            !m.dropped
                && m.to == *role_name
                && m.purpose.as_deref() == Some("house_rules")
                && m.file.as_deref() == Some(dest.as_str())
        });
        if already_queued {
            continue;
        }
        out.push(OwedStudioNotice {
            role: role_name.clone(),
            revision: diff.revision,
            dest,
            body: house_rules::format_live_notice(&diff),
        });
    }
    Ok(out)
}

/// File name for a queued stage -> Hollywood house-rule revision notice.
pub(crate) fn hollywood_notice_file(revision: u64) -> String {
    format!("messages/rev{revision}-house-rules.md")
}

/// Compute owed `(HNotice, revision)` for live Hollywood, if its matching rules changed.
pub(crate) fn owed_hollywood_notice(base: &Path, h: &HollywoodState) -> Option<(HNotice, u64)> {
    let meta = load_meta(base).ok()?;
    if meta.revision == 0 || meta.changes.is_empty() {
        return None;
    }
    let rules = list_rules(base).ok()?;
    let since_rev = load_notified(base).ok()?.hollywood;
    let diff = house_rules::live_role_diff(&meta, &rules, HOLLYWOOD, None, since_rev)?;
    let expected_file = hollywood_notice_file(diff.revision);
    let already_queued = h.messages.iter().any(|m| {
        !m.dropped
            && m.to == HOLLYWOOD
            && m.from == "stage"
            && m.studio.is_none()
            && m.file.as_deref() == Some(expected_file.as_str())
    });
    if already_queued {
        return None;
    }
    Some((
        HNotice {
            label: "house-rules",
            studio: None,
            role: None,
            source_seq: None,
            token: None,
            signal: None,
            body: house_rules::format_live_notice(&diff),
        },
        diff.revision,
    ))
}
