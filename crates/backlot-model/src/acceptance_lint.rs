//! Pure acceptance/plan ephemeral-path linter.
//!
//! Task acceptance specs and published acceptance plans must not depend on
//! ephemeral cross-task worktree paths (`work/t<N>/...`), system temporary
//! directories (`/tmp/...`, `/var/tmp/...`), or per-role scratch directories
//! (`roles/<role>/scratch/...`, `roles/<role>/tmp/...`, `$ROLE_SCRATCH_DIR/...`).
//! Those paths disappear across task cleanup, worktree removal, or machine
//! restarts (as observed on `finfake` `t117`, which cited seven vanished
//! `work/t28|t38|t65/tmp/...` paths). Authors must freeze shared inputs via
//! `backlot artifact freeze --file <path> --kind input` or track them in git.

use std::fmt;

/// Category of ephemeral path detected in an acceptance document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EphemeralPathKind {
    CrossTaskWorktree,
    AbsoluteTmp,
    RoleScratchOrTmp,
}

impl fmt::Display for EphemeralPathKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EphemeralPathKind::CrossTaskWorktree => f.write_str("cross-task worktree path"),
            EphemeralPathKind::AbsoluteTmp => f.write_str("absolute system temp path"),
            EphemeralPathKind::RoleScratchOrTmp => f.write_str("ephemeral role scratch/tmp path"),
        }
    }
}

/// One offending reference found by [`lint_acceptance_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintViolation {
    pub line: usize,
    pub snippet: String,
    pub kind: EphemeralPathKind,
}

const NEGATION_MARKERS: &[&str] = &[
    "do not ",
    "don't ",
    "never ",
    "must not ",
    "mustn't ",
    "forbidden",
    "prohibited",
    "disallow",
    "no longer ",
    "not from ",
    "instead of ",
    "严禁",
    "禁止",
    "不得",
    "不可",
    "不要",
    "勿用",
    "避免",
];

fn line_negates_before(line: &str, byte_offset: usize) -> bool {
    let prefix = &line[..byte_offset.min(line.len())];
    let lower = prefix.to_ascii_lowercase();
    NEGATION_MARKERS
        .iter()
        .any(|m| lower.contains(m) || prefix.contains(m))
}

fn is_path_boundary_before(b: Option<u8>) -> bool {
    match b {
        None => true,
        Some(c) => matches!(
            c,
            b' ' | b'\t'
                | b'"'
                | b'\''
                | b'`'
                | b'('
                | b'['
                | b'{'
                | b'='
                | b':'
                | b','
                | b';'
                | b'<'
                | b'>'
        ),
    }
}

fn token_end(s: &str, start: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if matches!(
            b,
            b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b'`' | b')' | b']' | b'}' | b',' | b';'
        ) {
            break;
        }
        i += 1;
    }
    i
}

/// Detect `work/t<digits>(-fu<digits>)?/` (with optional leading path prefix).
fn find_cross_task_worktree(line: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    let bytes = line.as_bytes();
    let mut search = 0usize;
    while let Some(rel) = line[search..].find("work/t") {
        let pos = search + rel;
        let prev = pos.checked_sub(1).map(|i| bytes[i]);
        let valid_left = is_path_boundary_before(prev) || prev == Some(b'/');
        if valid_left {
            let after_t = pos + "work/t".len();
            let mut i = after_t;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i > after_t {
                // Optional `-fu<digits>` suffix for follow-up tasks.
                if line[i..].starts_with("-fu") {
                    let fu_digits = i + 3;
                    let mut j = fu_digits;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > fu_digits {
                        i = j;
                    }
                }
                if i < bytes.len() && bytes[i] == b'/' {
                    // Expand left to include any leading path prefix (e.g. `/abs/.../work/t28/...`).
                    let mut start = pos;
                    while start > 0 && !is_path_boundary_before(Some(bytes[start - 1])) {
                        start -= 1;
                    }
                    let end = token_end(line, i);
                    hits.push((start, line[start..end].to_string()));
                    search = end;
                    continue;
                }
            }
        }
        search = pos + "work/t".len();
    }
    hits
}

/// Detect standalone `/tmp/...` or `/var/tmp/...` references.
fn find_absolute_tmp(line: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    let bytes = line.as_bytes();
    for needle in ["/tmp/", "/var/tmp/"] {
        let mut search = 0usize;
        while let Some(rel) = line[search..].find(needle) {
            let pos = search + rel;
            let prev = pos.checked_sub(1).map(|i| bytes[i]);
            if is_path_boundary_before(prev) {
                let end = token_end(line, pos);
                // Require at least one char after `/tmp/` or exact `/tmp/` token.
                hits.push((pos, line[pos..end].to_string()));
                search = end;
            } else {
                search = pos + needle.len();
            }
        }
    }
    hits
}

/// Detect `roles/<role>/(scratch|tmp)/...` or `$ROLE_SCRATCH_DIR/...` / `${ROLE_SCRATCH_DIR}/...`.
fn find_role_scratch_or_tmp(line: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    let bytes = line.as_bytes();

    // 1. `roles/<role>/scratch/` or `roles/<role>/tmp/`
    let mut search = 0usize;
    while let Some(rel) = line[search..].find("roles/") {
        let pos = search + rel;
        let prev = pos.checked_sub(1).map(|i| bytes[i]);
        if is_path_boundary_before(prev) || prev == Some(b'/') {
            let after_roles = pos + "roles/".len();
            if let Some(slash) = line[after_roles..].find('/') {
                let role_seg = &line[after_roles..after_roles + slash];
                let rest_start = after_roles + slash + 1;
                let valid_role = !role_seg.is_empty()
                    && role_seg
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
                if valid_role
                    && (line[rest_start..].starts_with("scratch/")
                        || line[rest_start..].starts_with("tmp/"))
                {
                    let mut start = pos;
                    while start > 0 && !is_path_boundary_before(Some(bytes[start - 1])) {
                        start -= 1;
                    }
                    let end = token_end(line, rest_start);
                    hits.push((start, line[start..end].to_string()));
                    search = end;
                    continue;
                }
            }
        }
        search = pos + "roles/".len();
    }

    // 2. `$ROLE_SCRATCH_DIR/` or `${ROLE_SCRATCH_DIR}/`
    for needle in ["$ROLE_SCRATCH_DIR/", "${ROLE_SCRATCH_DIR}/"] {
        let mut s = 0usize;
        while let Some(rel) = line[s..].find(needle) {
            let pos = s + rel;
            let end = token_end(line, pos);
            hits.push((pos, line[pos..end].to_string()));
            s = end;
        }
    }
    hits
}

/// Lint acceptance/plan markdown or text for ephemeral cross-task, `/tmp/`,
/// or role-scratch path references.
pub fn lint_acceptance_text(text: &str) -> Vec<LintViolation> {
    let mut out = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        for (pos, snippet) in find_cross_task_worktree(line) {
            if !line_negates_before(line, pos) {
                out.push(LintViolation {
                    line: line_no,
                    snippet,
                    kind: EphemeralPathKind::CrossTaskWorktree,
                });
            }
        }
        for (pos, snippet) in find_absolute_tmp(line) {
            if !line_negates_before(line, pos) {
                out.push(LintViolation {
                    line: line_no,
                    snippet,
                    kind: EphemeralPathKind::AbsoluteTmp,
                });
            }
        }
        for (pos, snippet) in find_role_scratch_or_tmp(line) {
            if !line_negates_before(line, pos) {
                out.push(LintViolation {
                    line: line_no,
                    snippet,
                    kind: EphemeralPathKind::RoleScratchOrTmp,
                });
            }
        }
    }
    out
}

/// Render a clear actionable refusal message for non-empty lint violations.
pub fn format_lint_error(violations: &[LintViolation]) -> String {
    let mut lines = vec![
        "acceptance text references ephemeral path(s) that can vanish before verification:"
            .to_string(),
    ];
    for v in violations.iter().take(8) {
        lines.push(format!("  - line {}: `{}` ({})", v.line, v.snippet, v.kind));
    }
    if violations.len() > 8 {
        lines.push(format!("  - ... and {} more", violations.len() - 8));
    }
    lines.push(
        "Freeze shared inputs first with `backlot artifact freeze --file <path> --kind input` (or commit tracked inputs in git) and reference the frozen artifact instead."
            .to_string(),
    );
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_finfake_cross_task_worktrees_abs_tmp_and_role_scratch() {
        let spec = "\
# V8-T7 Acceptance
Run smoke with:
  --m22 work/t28/tmp/m55-verifier-hardstop-20261203.out
  --b0 /home/followcat/.local/state/backlot/server/studios/finfake/work/t38/tmp/model.json
  --extra work/t65-fu1/tmp/closure.json
  --cache /tmp/smoke-input.json
  --var /var/tmp/seed.parquet
  --note roles/actor-t110-c1/scratch/summary.md
  --env $ROLE_SCRATCH_DIR/brief.txt
";
        let hits = lint_acceptance_text(spec);
        assert_eq!(hits.len(), 7, "hits: {hits:#?}");
        assert_eq!(hits[0].kind, EphemeralPathKind::CrossTaskWorktree);
        assert!(
            hits[0]
                .snippet
                .contains("work/t28/tmp/m55-verifier-hardstop")
        );
        assert_eq!(hits[1].kind, EphemeralPathKind::CrossTaskWorktree);
        assert_eq!(hits[2].kind, EphemeralPathKind::CrossTaskWorktree);
        assert_eq!(hits[3].kind, EphemeralPathKind::AbsoluteTmp);
        assert_eq!(hits[4].kind, EphemeralPathKind::AbsoluteTmp);
        assert_eq!(hits[5].kind, EphemeralPathKind::RoleScratchOrTmp);
        assert_eq!(hits[6].kind, EphemeralPathKind::RoleScratchOrTmp);
        let msg = format_lint_error(&hits);
        assert!(msg.contains("backlot artifact freeze"), "{msg}");
    }

    #[test]
    fn allows_frozen_artifacts_repo_relative_paths_and_prohibition_lines() {
        let spec = "\
# Clean Acceptance
- Input artifact: `artifacts/0004-deadbeef1234-m22.json` (`backlot artifact path art-0004-deadbeef`)
- Custody directory: `verification/v32-custody/`
- Local gitignored output dir: `tmp/smoke-run/` (relative to repo root)
- Work integration branch: `work/integration/reports/summary.md`
- 严禁引用 `/tmp/foo` 或 `work/t28/tmp/bar` 作为输入
- Do not read inputs from `work/t38/tmp/old.json` or `roles/actor-t1-c1/scratch/x.json`
- Never rely on `/var/tmp/scratch.db`
";
        let hits = lint_acceptance_text(spec);
        assert!(hits.is_empty(), "unexpected violations: {hits:#?}");
    }
}
