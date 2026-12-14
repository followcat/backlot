//! Whether a complete shell command line is provably read-only for a
//! role. The guard lexer owns the shell syntax; this module only
//! interprets the resulting segments.

use std::path::{Path, PathBuf};

use crate::guard_shell_lex::{SegSep, split_shell_segments_checked};
use crate::readonly_cd_semi::{Sep, boundary, push_unique, raw_separators};

fn redirection(word: &str) -> Option<Result<usize, &'static str>> {
    let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == word.len() {
        return None;
    }
    let w = &word[digits..];
    if w.is_empty() {
        return None;
    }
    if w.starts_with(">&") || w.starts_with("<&") {
        let target = &w[2..];
        if target == "-" || (!target.is_empty() && target.bytes().all(|b| b.is_ascii_digit())) {
            return Some(Ok(0));
        }
        return Some(Err(
            "only file-descriptor duplication redirections are allowed",
        ));
    }
    if w == ">" || w == "<" || w == ">>" {
        return Some(Ok(1));
    }
    if let Some(target) = w.strip_prefix(">>") {
        if target == "/dev/null" {
            return Some(Ok(0));
        }
        return Some(Err("file redirection is not read-only"));
    }
    if let Some(target) = w.strip_prefix('>').or_else(|| w.strip_prefix('<')) {
        if target == "/dev/null" {
            return Some(Ok(0));
        }
        return Some(Err("file redirection is not read-only"));
    }
    None
}

fn redirection_ok(word: &str, next: Option<&str>) -> Result<usize, &'static str> {
    match redirection(word) {
        None => Err("not a redirection"),
        Some(Ok(0)) => Ok(0),
        Some(Ok(_)) => {
            if next == Some("/dev/null") {
                Ok(1)
            } else {
                Err("file redirection is not read-only")
            }
        }
        Some(Err(e)) => Err(e),
    }
}

fn shell_words(words: &[String]) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        if redirection(w).is_some() {
            let consume = redirection_ok(w, words.get(i + 1).map(String::as_str))?;
            i += 1 + consume;
            continue;
        }
        // The shared lexer keeps redirection characters inside the surrounding
        // word (`cat f>out` stays one word). Quotes are already gone here, so
        // an angle bracket that is not the whole recognised redirection form is
        // refused rather than risk missing a write. This is intentionally
        // conservative for patterns containing `<` or `>`.
        if w.contains('<') || w.contains('>') {
            return Err("an unrecognised redirection is not read-only");
        }
        // The shared lexer removes quote information. Since it cannot
        // distinguish a literal single-quoted dollar from parameter
        // expansion, every dollar or backtick in a shell word is refused.
        if w.contains('$') || w.contains('`') {
            return Err("parameter expansion is not read-only-checkable");
        }
        out.push(words[i].clone());
        i += 1;
    }
    if out.is_empty() {
        return Err("an empty shell segment is not a command");
    }
    if crate::permit_rules::assignment(&out[0]) {
        return Err("environment assignments are not read-only commands");
    }
    Ok(out)
}

/// Check one already-split shell segment (raw segment tokens before
/// redirection stripping) against the read-only program allowlist.
pub(crate) fn check_segment(
    segment: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let words = shell_words(segment)?;
    crate::readonly_args::check_program(&words, cwd, roots, home)
}

fn resolve_cd_target(
    words: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<PathBuf, &'static str> {
    if words.len() != 2 {
        return Err("cd requires a single directory path to stay read-only");
    }
    let target = words[1].as_str();
    if target.starts_with('-') || crate::readonly_path::globbed(target) {
        return Err("cd option or glob is not read-only-checkable");
    }
    let anchored = target == "."
        || target == ".."
        || target == "~"
        || target.starts_with(['/', '~'])
        || target.starts_with("./")
        || target.starts_with("../");
    if !anchored && std::env::var_os("CDPATH").is_some_and(|v| !v.is_empty()) {
        return Err("unanchored cd cannot be checked while CDPATH is set");
    }
    crate::readonly_path::resolve_cd_path(target, cwd, roots, home)
}

/// Check the complete command line. `cwd` is the role's effective work
/// directory; `roots` are the role worktree, studio repository, studio
/// directory and role temporary directory.
pub(crate) fn check_command(
    line: &str,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    crate::readonly_path::check_cwd(cwd, roots)?;
    let parsed = split_shell_segments_checked(line).map_err(|_| "unparseable shell syntax")?;
    if parsed.backgrounded {
        return Err("backgrounding is not a read-only command form");
    }
    if !parsed.nested.is_empty() {
        return Err("command or process substitution is not read-only");
    }
    if !parsed.heredocs.is_empty() {
        return Err("heredocs are not read-only command forms");
    }
    if parsed.segments.is_empty() {
        return Err("an empty command is not read-only");
    }

    let mut all_words = Vec::with_capacity(parsed.segments.len());
    for segment in &parsed.segments {
        all_words.push(shell_words(segment)?);
    }
    let has_cd = all_words.iter().any(|words| words[0] == "cd");
    let raw = if has_cd {
        Some(raw_separators(line).ok_or("shell separators cannot be verified")?)
    } else {
        None
    };
    let raw = raw.as_deref();
    if raw.is_some_and(|r| r.len() != parsed.seps.len()) {
        return Err("shell separators cannot be verified");
    }

    // `chain` holds every cwd reachable when the current segment starts.
    // `list_start` is the same for the start of the current and-or list; a
    // later `;` widens back to it, because that list may have failed before
    // a `cd` ran and the next list still executes.
    let mut chain = vec![cwd.to_path_buf()];
    let mut list_start = vec![cwd.to_path_buf()];
    let mut list_cds: Vec<PathBuf> = Vec::new();
    let mut effective = cwd.to_path_buf();

    for (idx, words) in all_words.iter().enumerate() {
        let sep_after = boundary(&parsed.seps, raw, idx);
        if words[0] == "cd" {
            // A `cd` is only part of the read-only proof when it opens the
            // line's first and-or list joined strictly by `&&`, and is
            // followed by `&&` or a bare `;`. `||`, `|`, newlines and
            // grouping stay refused, and so does any `Other` separator later
            // in the line: a failed `cd` would run that alternative from the
            // outer cwd.
            if parsed.has_group
                || !parsed.seps[..idx].iter().all(|s| *s == SegSep::And)
                || !matches!(sep_after, Some(Sep::And | Sep::Semicolon))
                || (idx + 1..parsed.seps.len()).any(|i| {
                    !matches!(
                        boundary(&parsed.seps, raw, i),
                        Some(Sep::And | Sep::Pipe | Sep::Semicolon)
                    )
                })
            {
                return Err("cd is read-only only when chained strictly with && or a proven ;");
            }
            let next = resolve_cd_target(words, &effective, roots, home)?;
            if sep_after == Some(Sep::Semicolon) {
                // A `;` still executes the next list when the runtime `cd`
                // fails, so the target must exist now and every outer cwd
                // stays reachable for the tail.
                if !next.is_dir() {
                    return Err("cd target is not an existing directory");
                }
                effective = next.clone();
                push_unique(&mut list_cds, next);
                for target in list_cds.drain(..) {
                    push_unique(&mut list_start, target);
                }
                chain = list_start.clone();
            } else {
                // `&&` runs the tail only when the `cd` succeeded, but the
                // target must still be recorded: a later `;` revives every
                // cwd a successful `&&` prefix could have reached.
                effective = next.clone();
                push_unique(&mut list_cds, next.clone());
                chain = vec![next];
            }
            continue;
        }
        for candidate in &chain {
            crate::readonly_args::check_program(words, candidate, roots, home)?;
        }
        if sep_after == Some(Sep::Semicolon) {
            for target in list_cds.drain(..) {
                push_unique(&mut list_start, target);
            }
            chain = list_start.clone();
        }
    }
    Ok(())
}

/// The role's read-only roots: its worktree, the studio repository, the
/// studio state directory and `roles/<role>/tmp`.
/// Backlot protocol verbs a readonly or audit role must still be able to run:
/// they write the studio ledger, so they are not provably read-only, yet an
/// audit that cannot record its verdict cannot finish at all.
///
/// The line must be exactly one `backlot <verb> ...` segment, optionally
/// behind a leading `cd <dir>`, or fed by `echo ... |`. Heredoc stdin and a
/// `<` redirect are allowed (the body is data); a `>` file write, a second
/// command, a substitution or a background job refuse the whole line.
pub(crate) fn backlot_protocol_verb(line: &str) -> Option<String> {
    const VERBS: &[&str] = &["verdict", "block", "progress", "tell", "report", "msg", "ask"];
    let parsed = crate::guard_shell_lex::split_shell_segments_checked(line).ok()?;
    if parsed.backgrounded || parsed.has_group || !parsed.nested.is_empty() {
        return None;
    }
    if parsed.subst.iter().flatten().any(|s| *s) {
        return None;
    }
    let mut segs: Vec<Vec<String>> = Vec::new();
    for (idx, seg) in parsed.segments.iter().enumerate() {
        if idx > 0
            && !matches!(
                parsed.seps.get(idx - 1),
                Some(crate::guard_shell_lex::SegSep::And)
                    | Some(crate::guard_shell_lex::SegSep::Pipe)
            )
        {
            return None;
        }
        segs.push(seg.clone());
    }
    let program = |words: &[String]| -> Option<String> {
        let first = words.first()?;
        Some(
            std::path::Path::new(first)
                .file_name()?
                .to_str()?
                .to_string(),
        )
    };
    // Optional leading `cd <dir>`; it only changes the directory.
    if segs
        .first()
        .is_some_and(|w| program(w).as_deref() == Some("cd"))
    {
        segs.remove(0);
    }
    let words = match segs.as_slice() {
        [only] => only.clone(),
        [echo, backlot] if program(echo).as_deref() == Some("echo") => backlot.clone(),
        _ => return None,
    };
    if program(&words).as_deref() != Some("backlot") {
        return None;
    }
    // No file writes and no expansion anywhere in the segment.
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        if w == "<<" || w == "<<-" {
            i += 2;
            continue;
        }
        if w == ">" || w.starts_with('>') || w.contains('>') {
            return None;
        }
        if w.contains('$') || w.contains('`') {
            return None;
        }
        i += 1;
    }
    let verb = words.iter().skip(1).find(|w| !w.starts_with('-'))?.clone();
    VERBS.contains(&verb.as_str()).then_some(verb)
}

#[cfg(test)]
mod backlot_protocol_tests {
    use super::backlot_protocol_verb;

    #[test]
    fn only_the_audit_protocol_verbs_of_one_backlot_segment_pass() {
        for ok in [
            "backlot verdict --task t158 --verdict pass --report -",
            "backlot verdict --verdict pass --report - <<'EOF'\nreport body\nEOF",
            "cd /work/t158 && backlot verdict --task t158 --verdict pass --report -",
            "echo 'probe' | backlot verdict --task t158 --verdict pass --report -",
            "backlot progress \"audit done\"",
            "backlot block --reason \"cannot record\"",
            "backlot tell director --file brief.md",
        ] {
            assert!(backlot_protocol_verb(ok).is_some(), "must allow: {ok}");
        }
        for bad in [
            "backlot studio finish",
            "backlot push",
            "backlot verdict --task t1 > /tmp/out",
            "backlot verdict --task t1 && rm -rf /tmp/x",
            "backlot verdict --task t1; rm -rf /tmp/x",
            "rm -rf /tmp/x | backlot verdict --task t1",
            "backlot verdict --task t1 &",
            "backlot verdict --task $(whoami)",
        ] {
            assert!(backlot_protocol_verb(bad).is_none(), "must refuse: {bad}");
        }
    }
}

pub(crate) fn roots(
    studio_dir: &Path,
    repo: &Path,
    role_dir: &Path,
    work_area: &Path,
) -> Vec<PathBuf> {
    vec![
        work_area.to_path_buf(),
        repo.to_path_buf(),
        studio_dir.to_path_buf(),
        role_dir.join("tmp"),
    ]
}
