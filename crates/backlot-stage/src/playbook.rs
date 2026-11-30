//! Studio kind playbooks (0.5.0 phase C): one markdown file per kind
//! under `prompts/kinds/`, each holding one `## <role>` section. A
//! rendered prompt gains only its own role's section — the producer's
//! when no kind is chosen comes from `kinds/none.md`, and every other
//! role gets nothing.

use backlot_model::event::StudioKind;

use crate::reconcile::RoleKind;

const NONE: &str = include_str!("../prompts/kinds/none.md");
const FIX: &str = include_str!("../prompts/kinds/fix.md");
const FEATURE: &str = include_str!("../prompts/kinds/feature.md");
const INVESTIGATE: &str = include_str!("../prompts/kinds/investigate.md");
const REVIEW: &str = include_str!("../prompts/kinds/review.md");

/// Every playbook file, `(kind name, text)`, for the tests that scan
/// the commands they teach.
#[cfg(test)]
pub(crate) const ALL: &[(&str, &str)] = &[
    ("none", NONE),
    ("fix", FIX),
    ("feature", FEATURE),
    ("investigate", INVESTIGATE),
    ("review", REVIEW),
];

/// The role markers a section starts at.
const ROLES: &[&str] = &["producer", "director", "writer", "actor", "supervisor"];

fn is_marker(line: &str) -> bool {
    line.strip_prefix("## ")
        .is_some_and(|rest| ROLES.contains(&rest))
}

fn file_for(kind: StudioKind) -> &'static str {
    match kind {
        StudioKind::Fix => FIX,
        StudioKind::Feature => FEATURE,
        StudioKind::Investigate => INVESTIGATE,
        StudioKind::Review => REVIEW,
    }
}

/// The `## <role>` section of `text`, without the marker line and
/// without surrounding blank lines. `""` when the file has no such
/// section.
pub(crate) fn section(text: &'static str, role: &str) -> &'static str {
    let marker = format!("## {role}");
    let mut offset = 0;
    let mut start: Option<usize> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if start.is_some() && is_marker(trimmed) {
            return text[start.unwrap_or(0)..offset].trim_matches('\n');
        }
        if trimmed == marker {
            start = Some(offset + line.len());
        }
        offset += line.len();
    }
    match start {
        Some(s) => text[s..].trim_matches('\n'),
        None => "",
    }
}

/// The playbook body one role's prompt gains. The supervisor has none;
/// a kindless studio gives only the producer its propose-a-kind
/// section.
pub(crate) fn body(kind: Option<StudioKind>, role: RoleKind) -> &'static str {
    match (kind, role) {
        (_, RoleKind::Supervisor) => "",
        (None, RoleKind::Producer) => section(NONE, "producer"),
        (None, _) => "",
        (Some(kind), role) => section(file_for(kind), role.name()),
    }
}
