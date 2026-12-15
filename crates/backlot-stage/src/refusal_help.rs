//! Actionable refusal messages and turn-sequence helpers for local
//! containment, readonly policies, and repeated-refusal loop breaking.

use std::collections::HashSet;
use std::path::Path;

use backlot_model::event::EventKind;

const STOP_GUIDANCE: &str = "Stage raised one attention to your reviewer. Stop running commands, end your turn immediately, and wait for guidance.";

/// Return `true` when `rule` describes a local workspace containment or
/// readonly guard refusal rather than a person-owned outward action.
pub(crate) fn is_local_containment_or_readonly_rule(rule: Option<&str>) -> bool {
    let Some(raw) = rule else {
        return false;
    };
    let base = raw.split(" via alias '").next().unwrap_or(raw);
    base == "git path outside work area"
        || base.starts_with("readonly ")
        || base.starts_with("audit/readonly task '")
        || (base.starts_with("task '") && base.contains(" is pending supervision"))
        || base == "touches BACKLOT_* environment"
        || base == "environment clearing (env -i)"
        || base == "git exec-path override"
        || base == "git hooksPath tampered"
        || base.starts_with("unknown git global option (")
        || base == "server socket or queue write"
        || base == crate::protected_guard::PROTECTED_EVIDENCE_RULE
        || base == crate::protected_guard::FROZEN_ARTIFACT_RULE
}

fn is_readonly_rule(rule: &str) -> bool {
    let base = rule.split(" via alias '").next().unwrap_or(rule);
    base.starts_with("readonly ") || base.starts_with("audit/readonly task '")
}

fn is_git_outside_work_area_rule(rule: &str) -> bool {
    let base = rule.split(" via alias '").next().unwrap_or(rule);
    base == "git path outside work area"
}

fn scratch_hint(role_dir: Option<&Path>) -> String {
    match role_dir {
        Some(rd) => format!(
            "write temporary files/repos under $ROLE_SCRATCH_DIR ({})",
            rd.join("scratch").display()
        ),
        None => "write temporary files/repos under $ROLE_SCRATCH_DIR".to_string(),
    }
}

fn check_logs_hint(studio_dir: Option<&Path>) -> String {
    match studio_dir {
        Some(sd) => format!(
            "inspect check logs under {}/checks/<seq>-<name>.log (checks/*.log)",
            sd.display()
        ),
        None => "inspect check logs under checks/<seq>-<name>.log (checks/*.log)".to_string(),
    }
}

fn local_refusal_message(
    header: &str,
    rule: &str,
    role_dir: Option<&Path>,
    studio_dir: Option<&Path>,
) -> String {
    let mut lines = vec![
        header.to_string(),
        "Scope: local guard refusal, not an outward action — do not run `backlot ask`.".to_string(),
        "Allowed alternatives:".to_string(),
        format!("- {}", scratch_hint(role_dir)),
        "- run declared test subsets with `backlot check-run <name> -- <subset>`".to_string(),
    ];
    if is_git_outside_work_area_rule(rule) {
        lines.push(
            "- inspect other branches/commits from your own worktree with `git show <sha>`, `git diff <a..b>`, or `git log backlot/<studio>/<task>` (do not pass `git -C` to another role's worktree)"
                .to_string(),
        );
    }
    if is_readonly_rule(rule) {
        lines.push(format!("- {}", check_logs_hint(studio_dir)));
    }
    lines.join("\n")
}

/// Format an agent-facing `GuardVerdict::Refuse` reason, distinguishing
/// local containment/readonly rules from person-owned outward commands.
pub(crate) fn format_guard_refusal(
    command: &str,
    rule: &str,
    snapshot_error: Option<&str>,
    role_dir: Option<&Path>,
    studio_dir: Option<&Path>,
) -> String {
    if let Some(err) = snapshot_error {
        return format!(
            "refused by backlot ({err}): {command} blocked until guard snapshot is valid"
        );
    }
    if is_local_containment_or_readonly_rule(Some(rule)) {
        let header = format!(
            "refused by backlot: {command} is blocked by local workspace/role policy ({rule})."
        );
        return local_refusal_message(&header, rule, role_dir, studio_dir);
    }
    format!("refused by backlot: {command} is the person's to run; ask with backlot ask ({rule})")
}

/// Format an agent-facing refusal for a readonly role attempting an IDE file
/// write/edit tool call.
pub(crate) fn format_readonly_tool_refusal(
    tool: &str,
    snapshot_error: Option<&str>,
    role_dir: Option<&Path>,
    studio_dir: Option<&Path>,
) -> String {
    if let Some(err) = snapshot_error {
        return format!(
            "refused by backlot ({err}): '{tool}' blocked until guard snapshot is valid"
        );
    }
    let header =
        format!("refused by backlot: readonly role cannot run '{tool}' (readonly file write).");
    local_refusal_message(&header, "readonly file write", role_dir, studio_dir)
}

/// Append the N=3 loop-breaker `STOP:` trailer when `stop_rule` is present.
pub(crate) fn append_loop_stop(reason: String, stop_rule: Option<&str>) -> String {
    match stop_rule {
        Some(rule) => format!("{reason}\nSTOP: refused 3 times for ({rule}). {STOP_GUIDANCE}"),
        None => reason,
    }
}

/// Compute the role's current turn sequence from `RoleStarted`, `RoleResumed`,
/// or a delivered `MessageQueued`/`ReportSent` addressed to `role`. Defaults to `0`.
pub(crate) fn role_turn_seq(sdir: &Path, role: &str) -> u64 {
    let Ok((events, _)) = crate::store::load_events(sdir) else {
        return 0;
    };
    let mut queued = HashSet::new();
    let mut max_seq = 0u64;
    for ev in &events {
        match &ev.kind {
            EventKind::MessageQueued { to, .. } | EventKind::ReportSent { to, .. }
                if to == role =>
            {
                queued.insert(ev.seq);
            }
            EventKind::RoleStarted { role: r, .. } | EventKind::RoleResumed { role: r, .. }
                if r == role =>
            {
                max_seq = max_seq.max(ev.seq);
            }
            EventKind::MessageDelivered { target } if queued.contains(target) => {
                max_seq = max_seq.max(ev.seq);
            }
            _ => {}
        }
    }
    max_seq
}

#[cfg(test)]
mod tests {
    use super::is_local_containment_or_readonly_rule;

    #[test]
    fn classifies_local_containment_readonly_and_outward_rules() {
        for r in [
            "git path outside work area",
            "git path outside work area via alias 'st'",
            "readonly role cannot run git writes",
            "readonly role allows read-only git commands only",
            "readonly file write",
            "audit/readonly task 't1' blocks git writes via alias 'ci'",
            "task 't1' is pending supervision; write actions belong to the reviewer",
            "touches BACKLOT_* environment",
            "environment clearing (env -i)",
            "git exec-path override",
            "git hooksPath tampered",
            "unknown git global option (--exec-path=/tmp)",
            "server socket or queue write",
        ] {
            assert!(is_local_containment_or_readonly_rule(Some(r)), "{r}");
        }
        assert!(!is_local_containment_or_readonly_rule(None));
        for r in [
            "git push to protected branch",
            "gh write",
            "remote command via ssh",
            "hc",
            "network tool (nc)",
            "socat",
            "systemd-run",
            "tmux",
            "person-only backlot command",
            "publish",
            "remote connection",
        ] {
            assert!(!is_local_containment_or_readonly_rule(Some(r)), "{r}");
        }
    }

    #[test]
    fn git_outside_work_area_refusal_suggests_own_worktree_git_commands() {
        let msg = super::format_guard_refusal(
            "git -C /work/other log",
            "git path outside work area",
            None,
            None,
            None,
        );
        assert!(msg.contains("git show <sha>"), "{msg}");
        assert!(msg.contains("git diff <a..b>"), "{msg}");
        assert!(msg.contains("do not pass `git -C`"), "{msg}");
    }
}
