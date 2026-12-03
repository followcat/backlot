//! The actor prompt's compact studio-orientation section (S1-b).
//!
//! The fixed guidance is a small template. Approved repo notes are flattened
//! to one line per entry and capped with the whole rendered section, so a
//! large or multi-repository note set can never paste unbounded operator text
//! into an actor prompt.

use std::fs;
use std::io;
use std::path::Path;

use backlot_model::event::CheckDecl;
use backlot_model::repo_notes::parse_sections;
use backlot_model::state::StudioState;

/// Hard byte cap for the whole rendered `## Studio orientation` section,
/// including its heading, fixed guidance, declared-check list and notes.
pub(crate) const ORIENTATION_CAP_BYTES: usize = 2_000;
/// The fixed template the orientation section renders from.
pub(crate) const TEMPLATE: &str = include_str!("../prompts/actor_orientation.md");

const CHECKS_CAP_BYTES: usize = 480;
const ASSIGNMENT_CAP_BYTES: usize = 160;
const TRUNCATED: &str = " …[truncated]";

/// One approved repo-note entry flattened for prompt rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApprovedNote {
    pub repo: String,
    pub entry_id: String,
    pub body: String,
}

/// The visible orientation text and the hash-stable form used as the
/// canonical prompt-hash input. The hash-stable form omits all note content:
/// note edits already have their own notice path, while checks and fixed
/// orientation text still move the hash.
pub(crate) struct RenderedOrientation {
    pub text: String,
    pub hash_input: String,
}

/// Read approved notes for the studio's source repositories. Notes belong to
/// real source checkouts, not materialized workspace worktrees; duplicates
/// collapse in `snapshot_repos` before they are read.
pub(crate) fn load_approved_notes(
    studio_dir: &Path,
    state: &StudioState,
    fallback_repo: &str,
) -> io::Result<Vec<ApprovedNote>> {
    let mut out = Vec::new();
    for repo in crate::repo_note_members::snapshot_repos(state, studio_dir, fallback_repo) {
        let Some(path) = crate::repo_note::existing_notes_path_for_studio_dir(studio_dir, &repo)
        else {
            continue;
        };
        let raw = fs::read_to_string(path)?;
        let label = repo_label(&repo);
        for section in parse_sections(&raw).into_values() {
            let body = compact(&section.body);
            if !body.is_empty() {
                out.push(ApprovedNote {
                    repo: label.clone(),
                    entry_id: section.entry_id,
                    body,
                });
            }
        }
    }
    Ok(out)
}

/// Render the orientation section. `hash_input` is the same fixed section
/// rendered as if no notes existed, so adding or editing approved notes does
/// not move `prompt_hash` while check and template changes still do.
pub(crate) fn render_section(checks: &[CheckDecl], notes: &[ApprovedNote]) -> RenderedOrientation {
    let checks_text = fit_bytes(&checks_text(checks), CHECKS_CAP_BYTES);
    let target_trap = match assignment(checks, "CARGO_TARGET_DIR=").filter(|v| !v.is_empty()) {
        Some(dir) => format!(
            "A shared `CARGO_TARGET_DIR` such as `{}` can serve stale rlibs across worktrees; if a result looks impossible, touch or refresh the relevant source and rebuild instead of debugging phantom errors. Never inspect or clean the shared cache directly.",
            template_safe(&fit_bytes(dir, ASSIGNMENT_CAP_BYTES))
        ),
        None => "A shared build cache can serve stale artifacts across worktrees; if a result looks impossible, refresh the relevant source and rebuild instead of debugging phantom errors. Never inspect or clean a shared cache directly.".to_string(),
    };
    let toolchain_trap = match assignment(checks, "RUSTUP_TOOLCHAIN=").filter(|v| !v.is_empty()) {
        Some(pin) => format!(
            "Rust is pinned to `RUSTUP_TOOLCHAIN={}`; failures appearing only on another toolchain are not evidence.",
            template_safe(&fit_bytes(pin, ASSIGNMENT_CAP_BYTES))
        ),
        None => "When the brief pins a toolchain, use that exact pin; failures appearing only on another toolchain are not evidence.".to_string(),
    };
    let build_tool = if checks.iter().any(|c| c.run.contains("cargo")) {
        "cargo"
    } else {
        "build"
    };
    let verification_rule = if checks.is_empty() {
        format!(
            "no checks are declared here; use only the acceptance's focused commands, and never use env-prefixed absolute-path {build_tool} commands."
        )
    } else {
        format!(
            "run declared checks with `backlot check-run <name>`; never copy a check's `run` or use env-prefixed absolute-path {build_tool} commands, which triggers Command Code permission prompts."
        )
    };
    RenderedOrientation {
        text: render_with(
            &checks_text,
            &target_trap,
            &toolchain_trap,
            &verification_rule,
            notes,
        ),
        hash_input: render_with(
            &checks_text,
            &target_trap,
            &toolchain_trap,
            &verification_rule,
            &[],
        ),
    }
}

fn render_with(
    checks_text: &str,
    target_trap: &str,
    toolchain_trap: &str,
    verification_rule: &str,
    notes: &[ApprovedNote],
) -> String {
    let base = substitute(
        TEMPLATE,
        &[
            ("orientation_checks", checks_text),
            ("target_trap", target_trap),
            ("toolchain_trap", toolchain_trap),
            ("verification_rule", verification_rule),
            ("orientation_notes", ""),
        ],
    ) + "\n";
    let notes_budget = ORIENTATION_CAP_BYTES.saturating_sub(base.len());
    let notes_text = render_notes(notes, notes_budget);
    let out = substitute(
        TEMPLATE,
        &[
            ("orientation_checks", checks_text),
            ("target_trap", target_trap),
            ("toolchain_trap", toolchain_trap),
            ("verification_rule", verification_rule),
            ("orientation_notes", &notes_text),
        ],
    ) + "\n";
    if out.len() <= ORIENTATION_CAP_BYTES {
        out
    } else {
        fit_bytes(&out, ORIENTATION_CAP_BYTES)
    }
}

fn checks_text(checks: &[CheckDecl]) -> String {
    if checks.is_empty() {
        return "none declared".to_string();
    }
    checks
        .iter()
        .map(|c| format!("`{}` (`backlot check-run {}`)", c.name, c.name))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_notes(notes: &[ApprovedNote], budget: usize) -> String {
    if budget == 0 {
        return String::new();
    }
    if notes.is_empty() {
        return fit_bytes("- none approved yet.", budget);
    }
    let text = notes
        .iter()
        .map(|n| {
            format!(
                "- {}/{}: {}",
                template_safe(&n.repo),
                template_safe(&n.entry_id),
                template_safe(&n.body)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    fit_bytes(&text, budget)
}

fn template_safe(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '{' => '(',
            '}' => ')',
            _ => c,
        })
        .collect()
}

fn compact(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn repo_label(repo: &str) -> String {
    Path::new(repo)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| repo.to_string())
}

fn assignment<'a>(checks: &'a [CheckDecl], key: &str) -> Option<&'a str> {
    checks.iter().find_map(|check| {
        check.run.split_whitespace().find_map(|word| {
            word.strip_prefix(key)
                .map(|value| value.trim_matches(|c| c == '"' || c == '\''))
        })
    })
}

fn fit_bytes(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_string();
    }
    if cap <= TRUNCATED.len() {
        return byte_prefix(text, cap).to_string();
    }
    let keep = cap - TRUNCATED.len();
    format!("{}{TRUNCATED}", byte_prefix(text, keep))
}

fn byte_prefix(text: &str, cap: usize) -> &str {
    let mut end = cap.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Substitute each placeholder exactly once in one pass, so inserted text can
/// never be reinterpreted as another placeholder.
fn substitute(template: &str, fields: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let key = &after[..end];
        if let Some((_, value)) = fields.iter().find(|(name, _)| *name == key) {
            out.push_str(value);
        } else {
            out.push_str(&rest[start..start + end + 2]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}
