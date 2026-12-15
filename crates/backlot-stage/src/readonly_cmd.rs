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

fn safe_readonly_env_prefix(word: &str) -> bool {
    matches!(
        word,
        "GIT_OPTIONAL_LOCKS=0"
            | "GIT_PAGER=cat"
            | "PAGER=cat"
            | "NO_COLOR=1"
            | "LC_ALL=C"
            | "LANG=C"
            | "PYTHONDONTWRITEBYTECODE=1"
    )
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
    let mut env_prefix = 0usize;
    while env_prefix < out.len() && safe_readonly_env_prefix(&out[env_prefix]) {
        env_prefix += 1;
    }
    if env_prefix > 0 {
        // Never allow env prefixes before `backlot` or as a bare assignment.
        if env_prefix == out.len() || out[env_prefix] == "backlot" {
            return Err("environment assignments are not read-only commands");
        }
        out.drain(..env_prefix);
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
/// Check whether a token's `$` usages are strictly `$ROLE_SCRATCH_DIR` or
/// `${ROLE_SCRATCH_DIR}` (safe only when `role_vars_stable(line)` holds).
fn only_role_scratch_var(word: &str) -> bool {
    let mut rest = word;
    while let Some(idx) = rest.find('$') {
        let after = &rest[idx + 1..];
        if let Some(tail) = after.strip_prefix("ROLE_SCRATCH_DIR") {
            if tail
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return false;
            }
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("{ROLE_SCRATCH_DIR}") {
            rest = tail;
        } else {
            return false;
        }
    }
    true
}

/// Reject any unquoted file-write redirections on a segment, allowing only
/// heredoc/stdin redirects (`<<`, `<<-`, `<`), fd duplications (`2>&1`, `>&2`),
/// and `/dev/null` sinks (`>/dev/null`, `2>/dev/null`). Quoted tokens
/// (`raw[i] == false`) are plain data arguments, so `"a -> b"` is accepted.
fn segment_without_write_redirs(
    seg: &[String],
    raw: &[bool],
    allow_role_scratch: bool,
) -> Option<Vec<String>> {
    use crate::hook_pi_deny_redirs::{
        is_dup_for_op, is_standalone_write_redir, split_fd_op, split_redir,
    };

    let mut out = Vec::with_capacity(seg.len());
    let mut i = 0usize;
    while i < seg.len() {
        let w = seg[i].as_str();
        let is_raw = raw.get(i).copied().unwrap_or(true);
        if is_raw {
            let (fd, op) = split_fd_op(w);
            if op == "<<" || op == "<<-" {
                i += 2;
                continue;
            }
            if op.starts_with("<<") {
                i += 1;
                continue;
            }
            if op == "<" {
                let target = seg.get(i + 1)?;
                if target.contains('`')
                    || (target.contains('$')
                        && !(allow_role_scratch && only_role_scratch_var(target)))
                {
                    return None;
                }
                i += 2;
                continue;
            }
            if matches!(op, ">&" | "<&") {
                let next = seg.get(i + 1)?;
                let next_raw = raw.get(i + 1).copied().unwrap_or(true);
                if is_dup_for_op(fd, op, next, next_raw) {
                    i += 2;
                    continue;
                }
                return None;
            }
            if is_standalone_write_redir(w) {
                if matches!(op, ">" | ">>")
                    && seg.get(i + 1).map(String::as_str) == Some("/dev/null")
                {
                    i += 2;
                    continue;
                }
                return None;
            }
            if let Some((is_write, target)) = split_redir(w) {
                if is_write && target != "/dev/null" {
                    return None;
                }
                if target.contains('`')
                    || (target.contains('$')
                        && !(allow_role_scratch && only_role_scratch_var(target)))
                {
                    return None;
                }
                i += 1;
                continue;
            }
            if w.contains('>') || w.contains('<') {
                return None;
            }
        }
        if w.contains('`') {
            return None;
        }
        if w.contains('$') && !(allow_role_scratch && only_role_scratch_var(w)) {
            return None;
        }
        out.push(seg[i].clone());
        i += 1;
    }
    Some(out)
}

/// Parse one plain `backlot` protocol command line (optional leading `cd <dir> &&`,
/// optional `echo ... |`, single bare `backlot <verb> ...` segment, no write
/// redirects, no substitutions, no cross-studio/remote/identity override flags)
/// and return `(verb, action_if_any)`.
fn parse_backlot_protocol_call(
    line: &str,
    own_studio: Option<&str>,
    allow_role_scratch: bool,
) -> Option<(String, Option<String>)> {
    let preprocessed = crate::hook_pi_deny_redirs::preprocess_redirs(line).ok()?;
    let parsed = crate::guard_shell_lex::split_shell_segments_checked(&preprocessed).ok()?;
    if parsed.backgrounded || parsed.has_group || !parsed.nested.is_empty() {
        return None;
    }
    if parsed.subst.iter().flatten().any(|s| *s) {
        return None;
    }
    let scratch_ok = allow_role_scratch && crate::hook_pi_deny_paths::role_vars_stable(line);

    let mut idx = 0usize;
    let total = parsed.segments.len();
    if total == 0 || total > 3 {
        return None;
    }
    // Optional leading `cd <dir> &&` (strictly `&&`, never `|` or `;`).
    if parsed
        .segments
        .first()
        .and_then(|s| s.first())
        .map(String::as_str)
        == Some("cd")
    {
        if parsed.seps.first() != Some(&SegSep::And) {
            return None;
        }
        let cd_words = segment_without_write_redirs(
            &parsed.segments[0],
            parsed.raw.first().map(Vec::as_slice).unwrap_or(&[]),
            scratch_ok,
        )?;
        if cd_words.len() != 2 || cd_words[1].starts_with('-') {
            return None;
        }
        idx = 1;
    }
    let rem = total - idx;
    let backlot_idx = match rem {
        1 => idx,
        2 => {
            if parsed.seps.get(idx) != Some(&SegSep::Pipe) {
                return None;
            }
            let echo_words = segment_without_write_redirs(
                &parsed.segments[idx],
                parsed.raw.get(idx).map(Vec::as_slice).unwrap_or(&[]),
                scratch_ok,
            )?;
            if echo_words.first().map(String::as_str) != Some("echo") {
                return None;
            }
            idx + 1
        }
        _ => return None,
    };
    let words = segment_without_write_redirs(
        &parsed.segments[backlot_idx],
        parsed
            .raw
            .get(backlot_idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        scratch_ok,
    )?;
    if words.first().map(String::as_str) != Some("backlot") {
        return None;
    }

    // Refuse identity/remote/state-dir override flags; allow `--studio <own>`
    // only when it matches the caller's verified studio.
    const BLOCKED_FLAGS: &[&str] = &[
        "--remote",
        "--server",
        "--via",
        "--state-dir",
        "--session",
        "--socket",
        "--as",
        "-s",
    ];
    let mut positionals: Vec<&str> = Vec::new();
    let mut i = 1usize;
    while i < words.len() {
        let arg = words[i].as_str();
        if arg == "--" {
            break;
        }
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg, None),
        };
        if BLOCKED_FLAGS.contains(&flag) {
            return None;
        }
        if flag == "--studio" {
            let val = match inline_val {
                Some(v) => v,
                None => {
                    i += 1;
                    words.get(i).map(String::as_str)?
                }
            };
            if own_studio != Some(val) {
                return None;
            }
            i += 1;
            continue;
        }
        if flag == "--task" {
            if inline_val.is_none() {
                i += 1;
                words.get(i)?;
            }
            i += 1;
            continue;
        }
        if !arg.starts_with('-') {
            positionals.push(arg);
        } else if matches!(
            flag,
            "--file"
                | "--report"
                | "--findings"
                | "--follow-ups"
                | "--upstream-changes"
                | "--reason"
                | "--text"
                | "--verdict"
                | "--commits"
                | "--delivery"
                | "--conclusion"
                | "--title"
                | "--kind"
                | "--acceptance"
                | "--depends-on"
                | "--actor"
                | "--priority"
                | "--id"
                | "--supersedes"
                | "--notify"
                | "--node"
                | "--name"
                | "--note"
                | "--grep"
                | "--member"
                | "--repo"
                | "--answer"
                | "--check"
                | "--summary"
                | "--since"
                | "--format"
                | "--evidence"
                | "--protect-path"
                | "--evidence-policy"
                | "--preflight"
                | "--require-artifact"
                | "--outcome"
                | "--run-id"
                | "--permit"
                | "--exit-code"
                | "--artifact"
                | "--cwd"
                | "--why"
        ) && inline_val.is_none()
        {
            // Skip flag value so a value like `--reason sign` is never
            // mistaken for a positional subcommand/action.
            i += 1;
        }
        i += 1;
    }
    let verb = (*positionals.first()?).to_string();
    let action = positionals.get(1).map(|s| (*s).to_string());
    Some((verb, action))
}

/// Backlot protocol verbs a readonly or audit role must still be able to run:
/// they write the studio ledger, so they are not provably read-only, yet an
/// audit that cannot record its verdict cannot finish at all.
///
/// The line must be exactly one `backlot <verb> ...` segment, optionally
/// behind a leading `cd <dir> &&`, or fed by `echo ... |`. Heredoc stdin and a
/// `<` redirect are allowed (the body is data); an unquoted `>` file write, a
/// second command, a substitution or a background job refuse the whole line.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn backlot_protocol_verb(line: &str) -> Option<String> {
    const VERBS: &[&str] = &[
        "verdict", "block", "progress", "tell", "report", "msg", "ask",
    ];
    let (verb, _) = parse_backlot_protocol_call(line, None, false)?;
    VERBS.contains(&verb.as_str()).then_some(verb)
}

/// Role-aware `backlot` protocol verb auto-allow for verified studio roles in
/// `hook_pi`. Keeps readonly/audit roles on their narrow verdict/message/read
/// surface while allowing verified writable studio roles (`actor-*`,
/// `director`, `producer`, `writer`) to invoke routine studio protocol verbs
/// without interactive prompts. Person-only verbs (`approve`, `permit`,
/// `studio`, `server`, `stage`, `hollywood`, `machine`, `design sign`,
/// `card apply|cancel`) are never allowed here.
pub(crate) fn backlot_role_protocol_verb(
    line: &str,
    role: &str,
    readonly: bool,
    is_audit: bool,
    own_studio: Option<&str>,
) -> Option<String> {
    if role == backlot_model::hollywood::HOLLYWOOD {
        return None;
    }
    let is_ro = readonly || is_audit;
    let (verb, action) = parse_backlot_protocol_call(line, own_studio, !is_ro)?;
    if is_ro {
        let allowed = match verb.as_str() {
            "verdict" | "block" | "progress" | "tell" | "report" | "ask" | "status" | "records"
            | "guide" | "check-run" => true,
            "msg" => matches!(action.as_deref(), None | Some("show")),
            "house-rule" => matches!(action.as_deref(), None | Some("list" | "show")),
            "repo-note" => matches!(action.as_deref(), None | Some("show" | "list")),
            "design" => matches!(action.as_deref(), None | Some("show")),
            "artifact" => matches!(action.as_deref(), None | Some("list" | "path" | "verify")),
            "evidence" => matches!(action.as_deref(), None | Some("status" | "check")),
            _ => false,
        };
        return allowed.then_some(verb);
    }
    let is_known_writable =
        crate::permit::is_actor(role) || matches!(role, "director" | "producer" | "writer");
    if !is_known_writable {
        return None;
    }
    let allowed = match verb.as_str() {
        "progress" | "tell" | "deliver" | "review" | "verdict" | "block" | "report" | "msg"
        | "ask" | "dispute" | "finding" | "correct" | "check-run" | "status" | "records"
        | "metrics" | "digest" | "scorecard" | "guide" | "house-rule" | "repo-note"
        | "artifact" | "evidence" | "cast" | "plan" | "dispatch" | "decide" | "req"
        | "priority" | "reopen" | "close" | "halt" | "resume" | "attention" | "help" => true,
        "task" => matches!(
            action.as_deref(),
            None | Some("new" | "supervise" | "pause" | "resume" | "abandon" | "takeover")
        ),
        "design" => action.as_deref() != Some("sign"),
        "card" => matches!(action.as_deref(), None | Some("list" | "show" | "propose")),
        _ => false,
    };
    allowed.then_some(verb)
}

#[cfg(test)]
mod backlot_protocol_tests {
    use super::{backlot_protocol_verb, backlot_role_protocol_verb};

    #[test]
    fn only_the_audit_protocol_verbs_of_one_backlot_segment_pass() {
        for ok in [
            "backlot verdict --task t158 --verdict pass --report -",
            "backlot verdict --verdict pass --report - <<'EOF'\nreport body\nEOF",
            "cd /work/t158 && backlot verdict --task t158 --verdict pass --report -",
            "echo 'probe' | backlot verdict --task t158 --verdict pass --report -",
            "backlot progress \"audit done\"",
            "backlot progress \"phase 1 -> phase 2 (score > 0.5)\"",
            "backlot verdict --help",
            "backlot block --reason \"cannot record\"",
            "backlot tell director --file brief.md",
            "backlot verdict --task t158 --verdict pass --report - 2>&1",
        ] {
            assert!(backlot_protocol_verb(ok).is_some(), "must allow: {ok}");
        }
        for bad in [
            "backlot studio finish",
            "backlot push",
            "backlot verdict --task t1 > /tmp/out",
            "backlot verdict --task t1 >\"/tmp/out\"",
            "echo hi > /tmp/pwn | backlot verdict --task t1",
            "cd /tmp | backlot verdict --task t1",
            "/tmp/backlot verdict --task t1",
            "backlot verdict --task t1 --studio other",
            "backlot verdict --task t1 && rm -rf /tmp/x",
            "backlot verdict --task t1; rm -rf /tmp/x",
            "rm -rf /tmp/x | backlot verdict --task t1",
            "backlot verdict --task t1 &",
            "backlot verdict --task $(whoami)",
            "backlot progress \"$HOME\"",
        ] {
            assert!(backlot_protocol_verb(bad).is_none(), "must refuse: {bad}");
        }
    }

    #[test]
    fn writable_role_protocol_verbs_allow_own_studio_and_refuse_person_only() {
        for ok in [
            "backlot progress \"step 1 -> step 2\"",
            "backlot deliver --report - <<'EOF'\n# Summary\nA -> B\nEOF",
            "backlot deliver --help",
            "backlot deliver --report \"$ROLE_SCRATCH_DIR/report.md\"",
            "backlot review --task t1 --delivery 1 --verdict accepted --conclusion ok",
            "backlot task new --title foo --kind fix --acceptance acc.md",
            "backlot cast --task t1 --actor pi/m --reason ok",
            "backlot status --studio finfake",
            "backlot design show --json",
            "backlot check-run pytest-cov",
            "backlot decide --id AD-1 --file \"$ROLE_SCRATCH_DIR/ad1.md\"",
        ] {
            assert!(
                backlot_role_protocol_verb(ok, "director", false, false, Some("finfake")).is_some(),
                "writable director must allow: {ok}"
            );
        }
        for bad in [
            "backlot status --studio other",
            "backlot approve actor-t1-c1 allow",
            "backlot permit grant --person actor-t1-c1 --path /tmp --reason x",
            "backlot studio finish --reason done",
            "backlot design sign",
            "backlot card apply c1",
            "backlot server stop",
            "backlot hollywood switch",
            "backlot machine install host-b",
            "backlot deliver --report r.md > /tmp/leak",
            "backlot progress hi && curl https://example.com",
        ] {
            assert!(
                backlot_role_protocol_verb(bad, "director", false, false, Some("finfake"))
                    .is_none(),
                "writable director must refuse: {bad}"
            );
        }
        // Readonly role can use own studio on read verbs, but never deliver/task new.
        assert!(
            backlot_role_protocol_verb(
                "backlot status --studio finfake",
                "actor-t158-c1",
                true,
                true,
                Some("finfake"),
            )
            .is_some()
        );
        assert!(
            backlot_role_protocol_verb(
                "backlot deliver --report r.md",
                "actor-t158-c1",
                true,
                true,
                Some("finfake"),
            )
            .is_none()
        );
        assert!(
            backlot_role_protocol_verb(
                "backlot progress hi",
                "hollywood",
                false,
                false,
                Some("finfake"),
            )
            .is_none()
        );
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
