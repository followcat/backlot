//! Stage-side snippet reader for `StudioSummary.exchange`: reads at
//! most the first 4 KiB of the ≤ `MAX_STUDIO_EXCHANGE` user-facing
//! `messages/…` and `reports/…` files per studio, strictly validated
//! inside `<base>/studios/<studio>/` via `report_relpath` +
//! `canonicalize()`, and caches immutable `(studio, seq)` previews —
//! the one-line snippet and the body excerpt, cut in the same read.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use backlot_model::state::StudioState;
use backlot_model::summary::{HEADLINE_CHARS, MAX_EXCHANGE_BODY_CHARS, studio_exchange_files};

use crate::store;

const SNIPPET_READ_CAP: u64 = 4096;

/// One exchange turn's preview: the first meaningful line and the body
/// excerpt behind it, both cut from the same bounded read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExchangePreview {
    pub line: String,
    pub body: Option<String>,
}

/// Strip a Markdown ATX heading prefix (`# `, `## `, …) while keeping
/// bare `#7` issue/seq tokens.
fn strip_heading(trimmed: &str) -> &str {
    let without_hashes = trimmed.trim_start_matches('#');
    if without_hashes.len() < trimmed.len() && without_hashes.starts_with(char::is_whitespace) {
        without_hashes.trim_start()
    } else {
        trimmed
    }
}

/// Plain-text form of one Markdown line: a heading or bullet marker is
/// dropped, control characters are removed, and the rest is trimmed.
fn plain_line(raw: &str) -> String {
    let trimmed = raw.trim();
    let line = strip_heading(trimmed);
    let line = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
        .map(str::trim_start)
        .unwrap_or(line);
    line.chars().filter(|c| !c.is_control()).collect()
}

/// First non-empty plain line, capped at [`HEADLINE_CHARS`].
fn first_meaningful_line(content: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = plain_line(raw_line);
        if line.is_empty() {
            continue;
        }
        let cleaned: String = line.chars().take(HEADLINE_CHARS).collect();
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

/// The body excerpt: every plain line after the one the snippet names,
/// capped at [`MAX_EXCHANGE_BODY_CHARS`]. `None` when nothing is left.
fn body_excerpt(content: &str, snippet: &str) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in content.lines() {
        let line = plain_line(raw);
        if line.is_empty() {
            continue;
        }
        // The snippet already shows the first line — leave it out.
        if lines.is_empty() && (line == snippet || line.starts_with(snippet)) {
            continue;
        }
        lines.push(line);
    }
    let joined = lines.join("\n");
    let capped: String = joined.chars().take(MAX_EXCHANGE_BODY_CHARS).collect();
    let trimmed = capped.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Read one studio-relative `messages/…` or `reports/…` file under
/// `dir` and cut both its snippet and body excerpt from one bounded
/// read. `None` if the path is missing, empty, or outside `dir`.
pub(crate) fn read_preview(dir: &Path, raw: &str) -> Option<ExchangePreview> {
    let rel = crate::hwood_read::report_relpath(Path::new(raw)).ok()?;
    let under_exchange = rel.components().next().is_some_and(|c| {
        matches!(
            c,
            std::path::Component::Normal(root) if root == "messages" || root == "reports"
        )
    });
    if !under_exchange {
        return None;
    }
    let root = dir.canonicalize().ok()?;
    let real = dir.join(&rel).canonicalize().ok()?;
    if !real.starts_with(&root) || !real.is_file() {
        return None;
    }
    let file = std::fs::File::open(&real).ok()?;
    let mut bytes = Vec::new();
    file.take(SNIPPET_READ_CAP).read_to_end(&mut bytes).ok()?;
    let content = String::from_utf8_lossy(&bytes);
    let line = first_meaningful_line(&content)?;
    let body = body_excerpt(&content, &line);
    Some(ExchangePreview { line, body })
}

/// Extract a single clean preview line from a studio-relative file, or
/// `None` if missing, empty, or outside `dir`.
#[cfg(test)]
pub(crate) fn read_snippet(dir: &Path, raw: &str) -> Option<String> {
    read_preview(dir, raw).map(|preview| preview.line)
}

/// A `(studio, ledger seq)` key.
type StudioSeq = (String, u64);
/// `(studio, seq) -> text`, used for both snippets and body excerpts.
pub(crate) type ExchangeText = BTreeMap<StudioSeq, String>;

/// Build `(studio, seq) -> snippet` and `(studio, seq) -> body` for all
/// active exchange entries, populating and pruning `cache` so each
/// immutable ledger copy is read from disk at most once.
pub(crate) fn studio_snippets(
    base: &Path,
    studios: &[(String, StudioState)],
    cache: &mut BTreeMap<StudioSeq, ExchangePreview>,
) -> (ExchangeText, ExchangeText) {
    let mut needed = BTreeSet::new();
    let mut snippets = BTreeMap::new();
    let mut bodies = BTreeMap::new();
    for (name, state) in studios {
        if crate::cli::valid_studio_name(name) {
            let dir = store::studio_dir(base, name);
            for (seq, rel) in studio_exchange_files(state) {
                let key = (name.clone(), seq);
                needed.insert(key.clone());
                let preview = match cache.get(&key) {
                    Some(hit) => Some(hit.clone()),
                    None => {
                        let read = read_preview(&dir, &rel);
                        if let Some(preview) = &read {
                            cache.insert(key.clone(), preview.clone());
                        }
                        read
                    }
                };
                let Some(preview) = preview else {
                    continue;
                };
                snippets.insert(key.clone(), preview.line);
                if let Some(body) = preview.body {
                    bodies.insert(key, body);
                }
            }
        }
    }
    cache.retain(|k, _| needed.contains(k));
    (snippets, bodies)
}
