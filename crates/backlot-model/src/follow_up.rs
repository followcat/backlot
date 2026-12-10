//! Follow-up specs on accepted reviews and passing audit verdicts
//! (Direction C, AD-54): pure data and write-time gates.

use std::collections::BTreeSet;

use crate::event::Severity;
use crate::refusal::Refusal;
use crate::state::{StudioConfig, Task};
use serde::{Deserialize, Serialize};

/// Most items one follow-up payload may carry.
pub const MAX_FOLLOW_UPS: usize = 3;
pub const MAX_FOLLOW_UP_FILES: usize = 2;

/// Separate from [`crate::event::Cause`], which attributes defects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpCategory {
    Style,
    Docs,
    Cleanup,
    TestPolish,
    EdgeCase,
    #[serde(other)]
    Unknown,
}

/// One item recorded on an accepted review or passing audit verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSpec {
    pub id: String,
    pub title: String,
    pub location: String,
    pub category: FollowUpCategory,
    pub severity: Severity,
    pub criterion: String,
}

/// Canonicalize a `location` to a relative file path (empty when none).
pub fn normalize_location_file(location: &str) -> String {
    let mut path = location.trim().to_string();
    while let Some(colon) = path.rfind(':') {
        if !span_token(&path[colon + 1..]) {
            break;
        }
        path.truncate(colon);
    }
    let path = path.replace('\\', "/");
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if out.last().is_some_and(|last| *last != "..") {
                out.pop();
            } else {
                out.push("..");
            }
        } else {
            out.push(seg);
        }
    }
    out.join("/")
}

fn span_token(tail: &str) -> bool {
    let mut rest = tail;
    let Some(r) = digits(rest) else {
        return false;
    };
    rest = r;
    if let Some(r) = rest.strip_prefix(':') {
        let Some(r) = digits(r) else {
            return false;
        };
        rest = r;
    }
    if let Some(r) = rest.strip_prefix('-') {
        let Some(r) = digits(r) else {
            return false;
        };
        rest = r;
        if let Some(r) = rest.strip_prefix(':') {
            let Some(r) = digits(r) else {
                return false;
            };
            rest = r;
        }
    }
    rest.is_empty()
}

fn digits(s: &str) -> Option<&str> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    (end > 0).then(|| &s[end..])
}

/// The four gates; empty `items` stays valid.
pub fn validate(
    studio: &StudioConfig,
    target: &Task,
    delivery: u32,
    items: &[FollowUpSpec],
) -> Result<(), Refusal> {
    if items.is_empty() {
        return Ok(());
    }
    let invalid = Refusal::InvalidFollowUps;
    if !studio.checks.is_empty() {
        let missing = target.checks_missing(delivery, &studio.checks);
        if !missing.is_empty() {
            return Err(invalid(format!(
                "follow-ups require every declared check recorded on delivery {delivery}; missing: {}",
                missing.join(", ")
            )));
        }
        let failed = target.checks_failed(delivery, &studio.checks);
        if !failed.is_empty() {
            return Err(invalid(format!(
                "follow-ups require passing declared checks on delivery {delivery}; failed: {}",
                failed.join(", ")
            )));
        }
    }
    if items.len() > MAX_FOLLOW_UPS {
        return Err(invalid(format!(
            "at most {MAX_FOLLOW_UPS} follow-ups may be recorded (got {})",
            items.len()
        )));
    }
    let mut ids = BTreeSet::new();
    let mut files = BTreeSet::new();
    for item in items {
        if item.severity != Severity::Low {
            return Err(invalid(format!(
                "follow-up '{}' is {:?}; only low severity is allowed, use --verdict changes-requested",
                item.id.trim(),
                item.severity
            )));
        }
        if item.category == FollowUpCategory::Unknown {
            return Err(invalid(format!(
                "follow-up '{}' has an unknown category; expected one of style, docs, cleanup, test_polish, edge_case",
                item.id.trim()
            )));
        }
        let empty = [
            ("id", &item.id),
            ("title", &item.title),
            ("location", &item.location),
            ("criterion", &item.criterion),
        ]
        .into_iter()
        .find(|(_, value)| value.trim().is_empty());
        if let Some((field, _)) = empty {
            return Err(invalid(format!(
                "follow-up '{}' has an empty {field}",
                item.id.trim()
            )));
        }
        let path = normalize_location_file(&item.location);
        if path.is_empty() {
            return Err(invalid(format!(
                "follow-up '{}' has a location with no file path ('{}')",
                item.id.trim(),
                item.location.trim()
            )));
        }
        files.insert(path);
        if !ids.insert(item.id.trim().to_string()) {
            return Err(invalid(format!(
                "duplicate follow-up id '{}'",
                item.id.trim()
            )));
        }
    }
    if files.len() > MAX_FOLLOW_UP_FILES {
        return Err(invalid(format!(
            "follow-ups may touch at most {MAX_FOLLOW_UP_FILES} distinct files (got {}: {})",
            files.len(),
            files.iter().cloned().collect::<Vec<_>>().join(", ")
        )));
    }
    Ok(())
}
