//! Platform-level protected evidence path globs (`protected_paths` / `protect_paths`).
//!
//! Patterns are normalized repo-relative paths or globs (e.g.
//! `verification/v32-custody/**`, `evidence/`, `reports/final-*.json`).
//! Guards reject destructive shell commands (`rm`, `rmdir`, `unlink`, `mv`,
//! `truncate`, `shred`, `git clean`, `git rm`, `git checkout --`, `git restore`,
//! `git reset --hard`), overwrite redirections (`>`), and editor overwrites on
//! any matching path — as well as deleting an ancestor directory that contains
//! a protected subtree (e.g. `rm -rf verification` when
//! `verification/v32-custody/**` is protected).

use std::collections::BTreeSet;

use crate::refusal::Refusal;

/// Normalize a repo-relative path or pattern: strip leading `./` segments,
/// collapse repeated `/`, and strip trailing `/` (unless empty).
pub fn normalize_rel_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        parts.push(seg);
    }
    parts.join("/")
}

/// Validate a list of repo-relative `protected_paths` / `protect_paths` globs.
pub fn validate_protected_paths(patterns: &[String]) -> Result<(), Refusal> {
    let mut seen = BTreeSet::new();
    for raw in patterns {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(Refusal::InvalidProtectedPath(
                "protected_paths entry cannot be empty".into(),
            ));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(Refusal::InvalidProtectedPath(format!(
                "protected_paths entry '{raw}' contains control characters"
            )));
        }
        if trimmed.starts_with('/') || trimmed.starts_with('~') {
            return Err(Refusal::InvalidProtectedPath(format!(
                "protected_paths entry '{raw}' must be repo-relative (not absolute)"
            )));
        }
        let norm = normalize_rel_path(trimmed);
        if norm.is_empty() {
            return Err(Refusal::InvalidProtectedPath(format!(
                "protected_paths entry '{raw}' cannot target repository root"
            )));
        }
        if norm.split('/').any(|seg| seg == "..") {
            return Err(Refusal::InvalidProtectedPath(format!(
                "protected_paths entry '{raw}' cannot contain '..'"
            )));
        }
        if !seen.insert(norm) {
            return Err(Refusal::InvalidProtectedPath(format!(
                "duplicate protected_paths entry '{raw}'"
            )));
        }
    }
    Ok(())
}

/// Match a single path segment against a glob segment supporting `*` and `?`.
fn seg_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn segs_match(pat: &[&str], path: &[&str]) -> bool {
    if pat.is_empty() {
        return path.is_empty();
    }
    if pat[0] == "**" {
        if pat.len() == 1 {
            return true;
        }
        // `**` matches 0 or more segments.
        for skip in 0..=path.len() {
            if segs_match(&pat[1..], &path[skip..]) {
                return true;
            }
        }
        return false;
    }
    if path.is_empty() {
        return false;
    }
    seg_match(pat[0], path[0]) && segs_match(&pat[1..], &path[1..])
}

/// Whether repo-relative `rel_path` matches `pattern`.
///
/// A directory-style pattern without globs (e.g. `verification/v32-custody` or
/// `verification/v32-custody/`) matches both that directory and every
/// descendant under it, identical to `verification/v32-custody/**`.
pub fn glob_match(pattern: &str, rel_path: &str) -> bool {
    let pat_norm = normalize_rel_path(pattern);
    let path_norm = normalize_rel_path(rel_path);
    if pat_norm.is_empty() || path_norm.is_empty() {
        return false;
    }
    let pat_segs: Vec<&str> = pat_norm.split('/').collect();
    let path_segs: Vec<&str> = path_norm.split('/').collect();
    if segs_match(&pat_segs, &path_segs) {
        return true;
    }
    // `foo/bar/**` also protects the `foo/bar` directory itself.
    if pat_segs.last() == Some(&"**") && pat_segs.len() > 1 {
        let dir_prefix = &pat_segs[..pat_segs.len() - 1];
        if segs_match(dir_prefix, &path_segs) {
            return true;
        }
    }
    // Plain directory/prefix pattern (no `*` / `?`) protects all descendants.
    if !pat_norm.contains(['*', '?'])
        && path_segs.len() > pat_segs.len()
        && path_segs[..pat_segs.len()] == pat_segs[..]
    {
        return true;
    }
    false
}

/// Return the matching pattern if `rel_path` itself is protected.
pub fn matches_protected<'a>(patterns: &'a [String], rel_path: &str) -> Option<&'a str> {
    patterns
        .iter()
        .find(|p| glob_match(p, rel_path))
        .map(String::as_str)
}

/// Return a protected pattern if deleting/moving `rel_path` would touch a
/// protected file or directory:
/// 1. `rel_path` itself matches a protected pattern;
/// 2. `rel_path` is an ancestor directory (including `.` / empty root) of any
///    protected pattern; or
/// 3. `rel_path` contains a shell wildcard (`*`, `?`, `[`) whose prefix could
///    overlap a protected pattern (fail-closed on destructive globs).
pub fn matches_or_contains_protected<'a>(
    patterns: &'a [String],
    rel_path: &str,
) -> Option<&'a str> {
    if patterns.is_empty() {
        return None;
    }
    let norm = normalize_rel_path(rel_path);
    // Deleting repo root (`.` or `./`) contains every protected path.
    if norm.is_empty() {
        return patterns.first().map(String::as_str);
    }
    if let Some(hit) = matches_protected(patterns, &norm) {
        return Some(hit);
    }
    let path_segs: Vec<&str> = norm.split('/').collect();
    for pat in patterns {
        let pat_norm = normalize_rel_path(pat);
        if pat_norm.is_empty() {
            continue;
        }
        let pat_segs: Vec<&str> = pat_norm.split('/').collect();
        // Ancestor directory check: `verification` is an ancestor of `verification/v32-custody/**`.
        if path_segs.len() < pat_segs.len()
            && pat_segs[..path_segs.len()]
                .iter()
                .zip(path_segs.iter())
                .all(|(p, a)| *p == "**" || seg_match(p, a) || seg_match(a, p))
        {
            return Some(pat.as_str());
        }
        // Destructive glob check: `verification/*` or `*.json` or `verification/v32-custody/*`.
        if norm.contains(['*', '?', '[']) {
            let static_prefix: Vec<&str> = path_segs
                .iter()
                .copied()
                .take_while(|s| !s.contains(['*', '?', '[']))
                .collect();
            if static_prefix.is_empty() {
                // Top-level glob like `*` or `*.json` can match protected paths.
                return Some(pat.as_str());
            }
            let min_len = static_prefix.len().min(pat_segs.len());
            if static_prefix[..min_len]
                .iter()
                .zip(pat_segs[..min_len].iter())
                .all(|(a, p)| *p == "**" || seg_match(p, a))
            {
                return Some(pat.as_str());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_rejects_bad_protected_paths() {
        assert!(
            validate_protected_paths(&[
                "verification/v32-custody/**".into(),
                "reports/final-*.json".into(),
            ])
            .is_ok()
        );

        for bad in [
            vec!["".into()],
            vec!["/etc/passwd".into()],
            vec!["~/secrets/**".into()],
            vec!["../outside/**".into()],
            vec![".".into()],
            vec!["verification/v32".into(), "./verification/v32/".into()],
        ] {
            assert!(
                validate_protected_paths(&bad).is_err(),
                "must reject: {bad:?}"
            );
        }
    }

    #[test]
    fn matches_direct_descendant_ancestor_and_destructive_globs() {
        let pats = vec![
            "verification/v32-custody/**".to_string(),
            "evidence/final-*.json".to_string(),
        ];
        assert!(matches_protected(&pats, "verification/v32-custody/run1.json").is_some());
        assert!(matches_protected(&pats, "verification/v32-custody/sub/a.log").is_some());
        assert!(matches_protected(&pats, "verification/v32-custody").is_some());
        assert!(matches_protected(&pats, "evidence/final-01.json").is_some());
        assert!(matches_protected(&pats, "src/main.rs").is_none());
        assert!(matches_protected(&pats, "verification/other/a.json").is_none());

        // Ancestor directory & destructive wildcards are caught by matches_or_contains_protected.
        assert!(matches_or_contains_protected(&pats, "verification").is_some());
        assert!(matches_or_contains_protected(&pats, ".").is_some());
        assert!(matches_or_contains_protected(&pats, "verification/*").is_some());
        assert!(matches_or_contains_protected(&pats, "*").is_some());
        assert!(matches_or_contains_protected(&pats, "evidence").is_some());
        // Unrelated sibling directory/file is unaffected.
        assert!(matches_or_contains_protected(&pats, "tmp/test-output").is_none());
        assert!(matches_or_contains_protected(&pats, "verification/other/tmp.log").is_none());
    }
}
