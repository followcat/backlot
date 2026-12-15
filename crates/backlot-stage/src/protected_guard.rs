//! Platform-level no-delete / no-overwrite guard for frozen studio artifacts
//! (`<studio>/artifacts/`) and declared `protected_paths` / `protect_paths` globs.
//!
//! Shared across `guard_shell.rs`, `guard_git.rs`, `hook_pi_deny.rs`, and the
//! `editor` pre-tool check in `hook_pi.rs` so every runner (`pi`, `omp`,
//! `devin`, `claude`, `cursor`, `cmd`, `agy`, `cline`) enforces the same rules.

use std::path::{Path, PathBuf};

use backlot_model::protected_paths::{
    matches_or_contains_protected, matches_protected, normalize_rel_path,
};

use crate::hook_pi_deny_cmds::unwrap_cmd_index;
use crate::hook_pi_deny_paths::fold_lexical;
use crate::hook_pi_deny_redirs::{
    is_dup_for_op, is_standalone_write_redir, split_fd_op, split_redir, strip_segment_redirs_raw,
};
use crate::permit_cmd::deepest_canonical;

pub(crate) const PROTECTED_EVIDENCE_RULE: &str =
    "protected evidence path cannot be deleted or overwritten";
pub(crate) const FROZEN_ARTIFACT_RULE: &str =
    "frozen studio artifact cannot be modified or deleted";

fn resolve_candidate(raw: &str, cwd: &Path) -> PathBuf {
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    deepest_canonical(&fold_lexical(&joined))
}

fn rel_under_work_area(abs: &Path, work_area: Option<&Path>) -> Option<String> {
    let wa = work_area?;
    let canon_wa = deepest_canonical(wa);
    let rel = abs.strip_prefix(&canon_wa).ok()?;
    Some(normalize_rel_path(&rel.to_string_lossy()))
}

/// True when `abs` resolves inside `<state_dir>/artifacts` (or equals it).
pub(crate) fn path_is_studio_artifact(abs: &Path, state_dir: Option<&Path>) -> bool {
    let Some(sd) = state_dir else {
        return false;
    };
    let canon_art = deepest_canonical(&sd.join("artifacts"));
    abs == canon_art || abs.starts_with(&canon_art)
}

/// Check one target token against `<studio>/artifacts/` and `protected_paths`.
/// When `allow_append` is true, repo-relative `protected_paths` may be appended
/// (`>>`), while `<studio>/artifacts/` remains unconditionally immutable.
pub(crate) fn check_target(
    target: &str,
    cwds: &[PathBuf],
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    protected_paths: &[String],
    allow_append: bool,
    check_ancestors: bool,
) -> Result<(), &'static str> {
    if target.is_empty() || target == "-" {
        return Ok(());
    }
    if target == "/dev/null" {
        return Ok(());
    }
    let has_glob = target.contains(['*', '?', '[']);
    for cwd in cwds {
        if has_glob {
            // For wildcard operands (e.g. `rm -rf verification/*` or `rm -rf *`),
            // evaluate the lexical path relative to `work_area` directly.
            let p = Path::new(target);
            let lexical = fold_lexical(&if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            });
            if let Some(sd) = state_dir {
                let art_dir = deepest_canonical(&sd.join("artifacts"));
                let lex_s = lexical.to_string_lossy();
                if lex_s.contains("/artifacts")
                    || lexical.starts_with(&art_dir)
                    || art_dir.starts_with(&lexical)
                {
                    return Err(FROZEN_ARTIFACT_RULE);
                }
            }
            if !allow_append
                && !protected_paths.is_empty()
                && let Some(wa) = work_area
            {
                let canon_wa = deepest_canonical(wa);
                let canon_cwd = deepest_canonical(cwd);
                let rel = if let Ok(r) = lexical.strip_prefix(&canon_wa) {
                    Some(r.to_string_lossy().into_owned())
                } else if let Ok(r) = lexical.strip_prefix(wa) {
                    Some(r.to_string_lossy().into_owned())
                } else if !p.is_absolute()
                    && let Ok(cwd_rel) = canon_cwd.strip_prefix(&canon_wa)
                {
                    let combined = if cwd_rel.as_os_str().is_empty() {
                        target.to_string()
                    } else {
                        format!("{}/{}", cwd_rel.to_string_lossy(), target)
                    };
                    Some(combined)
                } else {
                    None
                };
                if let Some(rel) = rel
                    && matches_or_contains_protected(protected_paths, &rel).is_some()
                {
                    return Err(PROTECTED_EVIDENCE_RULE);
                }
            }
            continue;
        }
        let abs = resolve_candidate(target, cwd);
        if path_is_studio_artifact(&abs, state_dir) {
            return Err(FROZEN_ARTIFACT_RULE);
        }
        // Also refuse deleting an ancestor of `<studio>/artifacts` (e.g. `<studio>`).
        if check_ancestors && let Some(sd) = state_dir {
            let canon_art = deepest_canonical(&sd.join("artifacts"));
            if canon_art.starts_with(&abs) && abs.parent().is_some() {
                return Err(FROZEN_ARTIFACT_RULE);
            }
        }
        if !allow_append
            && !protected_paths.is_empty()
            && let Some(rel) = rel_under_work_area(&abs, work_area)
        {
            let hit = if check_ancestors {
                matches_or_contains_protected(protected_paths, &rel)
            } else {
                matches_protected(protected_paths, &rel)
            };
            if hit.is_some() {
                return Err(PROTECTED_EVIDENCE_RULE);
            }
        }
    }
    Ok(())
}

/// Check git subcommands (`clean`, `reset --hard`, `rm`, `mv`, `checkout --`,
/// `restore`) against `protected_paths`.
pub(crate) fn check_git_protected_args(
    subcmd: &str,
    args: &[String],
    cwd: &Path,
    work_area: Option<&Path>,
    protected_paths: &[String],
) -> Result<(), &'static str> {
    if protected_paths.is_empty() {
        return Ok(());
    }
    let cwds = [cwd.to_path_buf()];
    match subcmd {
        "clean" => Err(PROTECTED_EVIDENCE_RULE),
        "reset" => {
            if args.iter().any(|a| a == "--hard" || a == "--merge") {
                Err(PROTECTED_EVIDENCE_RULE)
            } else {
                Ok(())
            }
        }
        "rm" | "mv" => {
            let mut after_dd = false;
            for a in args {
                if !after_dd && a == "--" {
                    after_dd = true;
                    continue;
                }
                if !after_dd && a.starts_with('-') {
                    continue;
                }
                check_target(a, &cwds, work_area, None, protected_paths, false, true)?;
            }
            Ok(())
        }
        "restore" => {
            let staged_only = args.iter().any(|a| a == "--staged" || a == "-S")
                && !args.iter().any(|a| a == "--worktree" || a == "-W");
            if staged_only {
                return Ok(());
            }
            let mut after_dd = false;
            let mut skip_next = false;
            for a in args {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if !after_dd && a == "--" {
                    after_dd = true;
                    continue;
                }
                if !after_dd && matches!(a.as_str(), "-s" | "--source") {
                    skip_next = true;
                    continue;
                }
                if !after_dd && a.starts_with('-') {
                    continue;
                }
                check_target(a, &cwds, work_area, None, protected_paths, false, true)?;
            }
            Ok(())
        }
        "checkout" => {
            // Check pathspecs after `--` (e.g. `git checkout -- verification/v32-custody/`
            // or `git checkout HEAD -- verification/`), and `git checkout -- .`.
            if let Some(dd) = args.iter().position(|a| a == "--") {
                for a in &args[dd + 1..] {
                    check_target(a, &cwds, work_area, None, protected_paths, false, true)?;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn non_flag_operands<'a>(args: &'a [String], value_flags: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut after_dd = false;
    while i < args.len() {
        let a = args[i].as_str();
        if !after_dd && a == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !after_dd && value_flags.contains(&a) {
            i += 2;
            continue;
        }
        if !after_dd && a.starts_with('-') {
            i += 1;
            continue;
        }
        out.push(a);
        i += 1;
    }
    out
}

fn target_dir_values<'a>(args: &'a [String]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if matches!(a, "-t" | "--target-directory") {
            if let Some(v) = args.get(i + 1) {
                out.push(v.as_str());
            }
            i += 2;
            continue;
        }
        if let Some(v) = a.strip_prefix("--target-directory=") {
            out.push(v);
        }
        i += 1;
    }
    out
}

/// Check one lexed shell segment (after `preprocess_redirs`) against
/// `<studio>/artifacts/` and `protected_paths`.
pub(crate) fn check_protected_command_segment(
    seg: &[String],
    raw: &[bool],
    cwds: &[PathBuf],
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    protected_paths: &[String],
) -> Result<(), &'static str> {
    if state_dir.is_none() && protected_paths.is_empty() {
        return Ok(());
    }

    // 1. Check all unquoted write redirections on this segment.
    let mut i = 0usize;
    while i < seg.len() {
        let tok = seg[i].as_str();
        let is_raw = raw.get(i).copied().unwrap_or(true);
        if !is_raw {
            i += 1;
            continue;
        }
        let (fd, op) = split_fd_op(tok);
        let non_dup_gt_amp = op == ">&"
            && seg.get(i + 1).is_some_and(|next| {
                !is_dup_for_op(fd, op, next, raw.get(i + 1).copied().unwrap_or(true))
            });
        if is_standalone_write_redir(tok) || non_dup_gt_amp {
            let allow_append = matches!(op, ">>" | "&>>");
            if let Some(target) = seg.get(i + 1) {
                check_target(
                    target,
                    cwds,
                    work_area,
                    state_dir,
                    protected_paths,
                    allow_append,
                    false,
                )?;
            }
            i += 2;
            continue;
        }
        if let Some((true, target)) = split_redir(tok) {
            let allow_append = op.starts_with(">>") || op.starts_with("&>>");
            check_target(
                target,
                cwds,
                work_area,
                state_dir,
                protected_paths,
                allow_append,
                false,
            )?;
        }
        i += 1;
    }

    // 2. Strip redirections and unwrap wrappers/env assignments to inspect the program.
    let Ok((cmd_toks, _)) = strip_segment_redirs_raw(seg, raw) else {
        return Ok(());
    };
    let Ok(Some(idx)) = unwrap_cmd_index(&cmd_toks) else {
        return Ok(());
    };
    let prog = cmd_toks[idx].rsplit('/').next().unwrap_or(&cmd_toks[idx]);
    let args = &cmd_toks[idx + 1..];

    match prog {
        "rm" | "rmdir" | "unlink" | "shred" | "truncate" => {
            let skip = match prog {
                "truncate" => &["-s", "--size", "-r", "--reference"][..],
                "shred" => &["-n", "--iterations", "-s", "--size"][..],
                _ => &[][..],
            };
            for op in non_flag_operands(args, skip) {
                check_target(op, cwds, work_area, state_dir, protected_paths, false, true)?;
            }
        }
        "mv" => {
            for tdir in target_dir_values(args) {
                check_target(
                    tdir,
                    cwds,
                    work_area,
                    state_dir,
                    protected_paths,
                    false,
                    true,
                )?;
            }
            for op in non_flag_operands(args, &["-t", "--target-directory", "-S", "--suffix"]) {
                check_target(op, cwds, work_area, state_dir, protected_paths, false, true)?;
            }
        }
        "cp" | "install" | "ln" => {
            let tdirs = target_dir_values(args);
            for tdir in &tdirs {
                check_target(
                    tdir,
                    cwds,
                    work_area,
                    state_dir,
                    protected_paths,
                    false,
                    false,
                )?;
            }
            let skip = &[
                "-t",
                "--target-directory",
                "-S",
                "--suffix",
                "-m",
                "--mode",
                "-o",
                "--owner",
                "-g",
                "--group",
            ][..];
            let ops = non_flag_operands(args, skip);
            if tdirs.is_empty()
                && let Some(dest) = ops.last()
            {
                check_target(
                    dest,
                    cwds,
                    work_area,
                    state_dir,
                    protected_paths,
                    false,
                    false,
                )?;
            }
        }
        "dd" => {
            for a in args {
                if let Some(target) = a.strip_prefix("of=") {
                    check_target(
                        target,
                        cwds,
                        work_area,
                        state_dir,
                        protected_paths,
                        false,
                        false,
                    )?;
                }
            }
        }
        "tee" => {
            let append = args.iter().any(|a| {
                a == "--append"
                    || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('a'))
            });
            for op in non_flag_operands(args, &[]) {
                check_target(
                    op,
                    cwds,
                    work_area,
                    state_dir,
                    protected_paths,
                    append,
                    false,
                )?;
            }
        }
        "sed" => {
            let inplace = args.iter().any(|a| {
                a == "--in-place"
                    || a.starts_with("--in-place=")
                    || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('i'))
            });
            if inplace {
                let ops = non_flag_operands(args, &["-e", "--expression", "-f", "--file"]);
                let has_e_or_f = args
                    .iter()
                    .any(|a| matches!(a.as_str(), "-e" | "--expression" | "-f" | "--file"));
                let files = if has_e_or_f {
                    ops.as_slice()
                } else {
                    ops.get(1..).unwrap_or(&[])
                };
                for f in files {
                    check_target(f, cwds, work_area, state_dir, protected_paths, false, false)?;
                }
            }
        }
        "chmod" | "chown" | "chgrp" => {
            // Refuse `chmod +w` on frozen studio artifacts (`<studio>/artifacts/`).
            let ops = non_flag_operands(args, &["--reference"]);
            for op in ops.into_iter().skip(1) {
                for cwd in cwds {
                    let abs = resolve_candidate(op, cwd);
                    if path_is_studio_artifact(&abs, state_dir) {
                        return Err(FROZEN_ARTIFACT_RULE);
                    }
                }
            }
        }
        "git" => {
            if !protected_paths.is_empty() {
                let mut i = 0usize;
                let mut git_cwds = cwds.to_vec();
                while i < args.len() {
                    let a = args[i].as_str();
                    if a == "-C"
                        && let Some(dir) = args.get(i + 1)
                    {
                        git_cwds = git_cwds.iter().map(|c| resolve_candidate(dir, c)).collect();
                        i += 2;
                        continue;
                    }
                    if matches!(a, "-c" | "--git-dir" | "--work-tree" | "--namespace") {
                        i += 2;
                        continue;
                    }
                    if a.starts_with('-') {
                        i += 1;
                        continue;
                    }
                    let sub = a;
                    let sub_args = &args[i + 1..];
                    for c in &git_cwds {
                        check_git_protected_args(sub, sub_args, c, work_area, protected_paths)?;
                    }
                    break;
                }
            }
        }
        "python" | "python3" | "node" | "perl" | "ruby" | "deno" | "bun" => {
            let joined = args.join(" ");
            let destructive_call = [
                "os.remove",
                "os.unlink",
                "os.rmdir",
                "shutil.rmtree",
                ".unlink(",
                ".rmdir(",
                "fs.rm",
                "fs.unlink",
                "rmSync",
                "unlinkSync",
                "rmdirSync",
                "truncateSync",
            ]
            .iter()
            .any(|m| joined.contains(m));
            if destructive_call {
                if state_dir.is_some() && joined.contains("artifacts") {
                    return Err(FROZEN_ARTIFACT_RULE);
                }
                for pat in protected_paths {
                    let prefix = normalize_rel_path(pat);
                    let root = prefix
                        .split(['*', '?', '['])
                        .next()
                        .unwrap_or("")
                        .trim_end_matches('/');
                    if !root.is_empty() && joined.contains(root) {
                        return Err(PROTECTED_EVIDENCE_RULE);
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Check an IDE `write` / `edit` tool call (`editor` hook target).
///
/// - `<studio>/artifacts/` is always refused (even for new files).
/// - A `protected_paths` target that ALREADY exists on disk is refused
///   (protecting recorded evidence against overwrites while still permitting
///   creating brand-new files inside a protected custody directory).
pub(crate) fn check_editor_path(
    raw_path: &str,
    eff_cwd: &Path,
    work_area: Option<&Path>,
    state_dir: Option<&Path>,
    protected_paths: &[String],
) -> Result<(), &'static str> {
    let abs = resolve_candidate(raw_path, eff_cwd);
    if path_is_studio_artifact(&abs, state_dir) {
        return Err(FROZEN_ARTIFACT_RULE);
    }
    if !protected_paths.is_empty()
        && let Some(rel) = rel_under_work_area(&abs, work_area)
        && matches_protected(protected_paths, &rel).is_some()
        && abs.exists()
    {
        return Err(PROTECTED_EVIDENCE_RULE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard_shell_lex::split_shell_segments_checked;
    use crate::hook_pi_deny_redirs::preprocess_redirs;
    use crate::test_support::TestDir;

    fn check_line(
        line: &str,
        cwd: &Path,
        work_area: &Path,
        state_dir: &Path,
        protected: &[String],
    ) -> Result<(), &'static str> {
        let pre = preprocess_redirs(line).unwrap();
        let parsed = split_shell_segments_checked(&pre).unwrap();
        let cwds = vec![cwd.to_path_buf()];
        for (idx, seg) in parsed.segments.iter().enumerate() {
            let raw = parsed.raw.get(idx).map(Vec::as_slice).unwrap_or(&[]);
            check_protected_command_segment(
                seg,
                raw,
                &cwds,
                Some(work_area),
                Some(state_dir),
                protected,
            )?;
        }
        Ok(())
    }

    #[test]
    fn blocks_deletes_and_overwrites_on_protected_paths_and_artifacts_while_allowing_reads_and_append()
     {
        let tmp = TestDir::new("bl-prot-guard");
        let sdir = tmp.join("studio");
        let work = sdir.join("work/t1");
        let custody = work.join("verification/v32-custody");
        let artifacts = sdir.join("artifacts");
        std::fs::create_dir_all(&custody).unwrap();
        std::fs::create_dir_all(&artifacts).unwrap();
        let existing = custody.join("run1.json");
        std::fs::write(&existing, b"{}").unwrap();
        let frozen = artifacts.join("0001-deadbeef-model.json");
        std::fs::write(&frozen, b"{}").unwrap();

        let pats = vec!["verification/v32-custody/**".to_string()];

        // All destructive/overwrite commands on protected paths MUST fail.
        for bad in [
            "rm verification/v32-custody/run1.json",
            "rm -rf verification/v32-custody",
            "rm -rf verification",
            "rm -rf verification/*",
            "mv verification/v32-custody/run1.json /tmp/gone",
            "truncate -s 0 verification/v32-custody/run1.json",
            "shred verification/v32-custody/run1.json",
            "echo x > verification/v32-custody/run1.json",
            "tee verification/v32-custody/run1.json",
            "sed -i 's/a/b/' verification/v32-custody/run1.json",
            "git clean -fd",
            "git reset --hard HEAD",
            "git rm verification/v32-custody/run1.json",
            "git checkout -- verification/v32-custody/run1.json",
            "git restore verification/v32-custody/run1.json",
            "python3 -c \"import shutil; shutil.rmtree('verification/v32-custody')\"",
        ] {
            assert!(
                check_line(bad, &work, &work, &sdir, &pats).is_err(),
                "must refuse: {bad}"
            );
        }

        // Frozen studio artifacts are unconditionally immutable.
        for bad_art in [
            format!("rm {}", frozen.display()),
            format!("echo x > {}", frozen.display()),
            format!("echo x >> {}", frozen.display()),
            format!("chmod 644 {}", frozen.display()),
            format!("rm -rf {}", artifacts.display()),
        ] {
            assert_eq!(
                check_line(&bad_art, &work, &work, &sdir, &pats),
                Err(FROZEN_ARTIFACT_RULE),
                "must refuse artifact mutation: {bad_art}"
            );
        }

        // Reads, git add, append-only `>>`, `tee -a`, and unrelated temp deletes MUST pass.
        for ok in [
            "cat verification/v32-custody/run1.json",
            "ls verification/v32-custody",
            "git add verification/v32-custody/run1.json",
            "echo log >> verification/v32-custody/run1.log",
            "tee -a verification/v32-custody/run1.log",
            "rm -rf tmp/test-scratch",
            "git restore --staged verification/v32-custody/run1.json",
        ] {
            assert!(
                check_line(ok, &work, &work, &sdir, &pats).is_ok(),
                "must allow: {ok}"
            );
        }

        // Editor tool: existing protected file refused, new file in protected dir allowed, artifacts always refused.
        assert!(
            check_editor_path(
                "verification/v32-custody/run1.json",
                &work,
                Some(&work),
                Some(&sdir),
                &pats,
            )
            .is_err()
        );
        assert!(
            check_editor_path(
                "verification/v32-custody/run2.json",
                &work,
                Some(&work),
                Some(&sdir),
                &pats,
            )
            .is_ok()
        );
        assert_eq!(
            check_editor_path(
                &artifacts.join("new.json").to_string_lossy(),
                &work,
                Some(&work),
                Some(&sdir),
                &pats,
            ),
            Err(FROZEN_ARTIFACT_RULE)
        );
    }

    #[test]
    fn deliver_evidence_enforces_vcs_and_artifact_policies() {
        use crate::cli::Caller;
        use crate::commands::{TaskPolicyInput, append_deliver, append_task_new_with_policy};
        use crate::store;
        use backlot_model::event::{EventKind, EvidencePolicy};
        use backlot_model::testkit::{ev, studio_kind};

        let tmp = TestDir::new("bl-deliver-ev");
        let repo = tmp.join("repo");
        let sdir = tmp.join("studio");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&sdir).unwrap();
        // Initialize a real temporary git repo with one commit.
        let run_git = |cwd: &Path, args: &[&str]| {
            let st = std::process::Command::new("git")
                .current_dir(cwd)
                .args(args)
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .output()
                .unwrap();
            assert!(
                st.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&st.stderr)
            );
        };
        run_git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "init\n").unwrap();
        run_git(&repo, &["add", "README.md"]);
        run_git(&repo, &["commit", "-m", "init"]);

        let mut init_kind = studio_kind();
        let (cand_name, actor_id) = if let EventKind::StudioCreated {
            repo: r,
            candidates,
            ..
        } = &mut init_kind
        {
            *r = repo.to_string_lossy().into_owned();
            (candidates[0].name.clone(), candidates[0].actor())
        } else {
            unreachable!()
        };
        let e1 = ev(1, "user", init_kind);
        let e2 = ev(
            2,
            "user",
            EventKind::ReqVersion {
                version: 1,
                file: "req/0002-req.md".into(),
                summary: "v1".into(),
            },
        );
        std::fs::write(
            sdir.join("events.jsonl"),
            format!(
                "{}\n{}\n",
                serde_json::to_string(&e1).unwrap(),
                serde_json::to_string(&e2).unwrap()
            ),
        )
        .unwrap();

        let dir_caller = Caller {
            studio: "acme".into(),
            role: "director".into(),
            task: None,
            session: None,
            via: None,
        };
        let acc = tmp.join("acc.md");
        std::fs::write(&acc, "Run verification and attach custody evidence.\n").unwrap();

        // Task t1: evidence_policy = vcs
        append_task_new_with_policy(
            &sdir,
            &dir_caller,
            "vcs task".into(),
            "verify".into(),
            acc.clone(),
            Vec::new(),
            false,
            TaskPolicyInput {
                protect_paths: vec!["verification/v32-custody/**".into()],
                evidence_policy: EvidencePolicy::Vcs,
                ..Default::default()
            },
        )
        .unwrap();
        // Task t2: evidence_policy = artifact
        append_task_new_with_policy(
            &sdir,
            &dir_caller,
            "artifact task".into(),
            "verify".into(),
            acc,
            Vec::new(),
            false,
            TaskPolicyInput {
                evidence_policy: EvidencePolicy::Artifact,
                ..Default::default()
            },
        )
        .unwrap();

        // Cast both tasks to the declared candidate.
        for task_id in ["t1", "t2"] {
            store::append(&sdir, |_, _| {
                Ok::<_, crate::cli::Fail>(store::Pending {
                    event: backlot_model::NewEvent::new(
                        dir_caller.by(),
                        EventKind::TaskCast {
                            task: task_id.into(),
                            candidate: cand_name.clone(),
                            actor: actor_id.clone(),
                            reason: "test".into(),
                            tier_override: false,
                            priority: None,
                        },
                    ),
                    files: Vec::new(),
                })
            })
            .unwrap();
        }

        // Create worktree for t1 and t2.
        let wt1 = sdir.join("work/t1");
        let wt2 = sdir.join("work/t2");
        run_git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "backlot/acme/t1",
                wt1.to_str().unwrap(),
            ],
        );
        run_git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "backlot/acme/t2",
                wt2.to_str().unwrap(),
            ],
        );

        let report = tmp.join("report.md");
        std::fs::write(&report, "# Delivery\nAll verified.\n").unwrap();

        // t1 (vcs): missing --evidence refuses.
        let a1 = Caller {
            studio: "acme".into(),
            role: "actor-t1-c1".into(),
            task: Some("t1".into()),
            session: None,
            via: None,
        };
        let err = append_deliver(
            &sdir,
            &a1,
            Some("HEAD".into()),
            report.clone(),
            Vec::new(),
            None,
            Vec::new(),
        )
        .unwrap_err();
        assert!(
            err.message().contains("requires --evidence"),
            "{}",
            err.message()
        );

        // t1 (vcs): untracked file refuses.
        let custody_dir = wt1.join("verification/v32-custody");
        std::fs::create_dir_all(&custody_dir).unwrap();
        let ev_file = custody_dir.join("run1.json");
        std::fs::write(&ev_file, br#"{"ok":true}"#).unwrap();
        let err = append_deliver(
            &sdir,
            &a1,
            Some("HEAD".into()),
            report.clone(),
            Vec::new(),
            None,
            vec![PathBuf::from("verification/v32-custody/run1.json")],
        )
        .unwrap_err();
        assert!(
            err.message().contains("not committed in git"),
            "{}",
            err.message()
        );

        // t1 (vcs): commit it and deliver succeeds!
        run_git(&wt1, &["add", "verification/v32-custody/run1.json"]);
        run_git(&wt1, &["commit", "-m", "record custody evidence"]);
        let evs = append_deliver(
            &sdir,
            &a1,
            Some("main..HEAD".into()),
            report.clone(),
            Vec::new(),
            None,
            vec![PathBuf::from("verification/v32-custody/run1.json")],
        )
        .expect("committed vcs evidence delivers");
        assert_eq!(evs.len(), 2);

        // t2 (artifact): freezes file into <studio>/artifacts/ (0444) and records id!
        let a2 = Caller {
            studio: "acme".into(),
            role: "actor-t2-c1".into(),
            task: Some("t2".into()),
            session: None,
            via: None,
        };
        let ev2 = wt2.join("smoke-output.json");
        std::fs::write(&ev2, br#"{"smoke":"pass"}"#).unwrap();
        let evs2 = append_deliver(
            &sdir,
            &a2,
            Some("HEAD".into()),
            report,
            Vec::new(),
            None,
            vec![ev2],
        )
        .expect("artifact evidence freezes and delivers");
        assert_eq!(evs2.len(), 2);

        let final_state = store::load_state(&sdir).unwrap();
        assert_eq!(
            final_state.tasks["t1"].deliveries[0].evidence_paths,
            vec!["verification/v32-custody/run1.json"]
        );
        assert_eq!(
            final_state.tasks["t2"].deliveries[0]
                .evidence_artifacts
                .len(),
            1
        );
        let art_id = &final_state.tasks["t2"].deliveries[0].evidence_artifacts[0];
        let art_path = sdir.join(&final_state.artifacts[art_id].file);
        assert!(art_path.is_file());
    }
}
