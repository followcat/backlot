//! Factual stage evidence and rework-delta formatting (S7-1a, anti-anchoring `9fba0c1c`).

use std::{collections::BTreeSet, ffi::OsStr, fmt::Write as _, path::*, time::Duration};

use backlot_model::{event::*, state::*, supervise::AuditVerdict};

use crate::{checks::log_rel, gitcmd::real_git_with_timeout};

pub(crate) struct ReworkDelta {
    pub markdown: String,
    #[allow(dead_code)] // Consumed by director review notices (S7-1b) and tests.
    pub director_already_accepted: bool,
}

pub(crate) fn format_stage_evidence(
    dir: &Path,
    s: &StudioState,
    t: &Task,
    p: &PendingSupervision,
) -> String {
    let mut out = String::from("## Stage-verified evidence (factual)\n\n");
    let del = t.deliveries.iter().find(|d| d.n == p.delivery);
    append_checks(&mut out, dir, s, t, p.delivery, del.map(|d| d.seq));
    let commits = del.map_or("", |d| &d.commits);
    append_diff_stat(&mut out, s, dir, &t.id, commits);
    if !p.upstream_changes.is_empty() {
        out.push_str("\n### Recorded upstream changes\n");
        for ch in &p.upstream_changes {
            let def = ch.defect.as_deref();
            let tail = def.map_or(String::new(), |d| format!(" (defect {d})"));
            let _ = writeln!(out, "- {}: reason: {}{tail}", ch.summary, ch.reason);
        }
    }
    out
}

pub(crate) fn format_rework_delta(
    s: &StudioState,
    d: &Path,
    t: &Task,
    dn: u32,
    audit: bool,
) -> Option<ReworkDelta> {
    let pn = (dn >= 2).then(|| dn - 1)?;
    let prev = t.deliveries.iter().find(|r| r.n == pn)?;
    let cur = t.deliveries.iter().find(|r| r.n == dn)?;
    let rev = t.reviews.iter().rfind(|r| r.delivery == pn);
    let acc = rev.is_some_and(|r| r.verdict == Verdict::Accepted);
    let mut out = String::new();
    git_delta(&mut out, s, d, &t.id, [prev, cur]);
    if !audit && acc {
        let _ = write!(out, "\nFast path: director already accepted d{pn}; ");
        out.push_str("only remaining findings require verification.\n");
    }
    append_open_findings(&mut out, s, t, pn);
    Some(ReworkDelta {
        markdown: out,
        director_already_accepted: acc,
    })
}

fn local_git(s: &StudioState) -> Option<&StudioConfig> {
    s.studio
        .as_ref()
        .filter(|c| !c.no_git && c.machine.is_none())
}

fn append_checks(o: &mut String, d: &Path, s: &StudioState, t: &Task, dn: u32, seq: Option<u64>) {
    o.push_str("### Stage checks\n");
    let decl = s.studio.as_ref().map_or(&[][..], |c| c.checks.as_slice());
    let loc = s.studio.as_ref().is_none_or(|c| c.machine.is_none());
    let chk: Vec<_> = t.checked_of(dn).collect();
    if chk.is_empty() {
        let names: Vec<_> = decl.iter().map(|c| c.name.as_str()).collect();
        if names.is_empty() {
            o.push_str("- (no stage checks declared)\n");
        } else {
            let _ = writeln!(o, "- (none recorded; declared: {})", names.join(", "));
        }
        return;
    }
    for r in &chk {
        let cmd = decl
            .iter()
            .find(|c| c.name == r.name)
            .map_or("(unknown)", |c| &c.run);
        let dlog = seq.map_or_else(|| "-".into(), |q| log_rel(q, &r.name));
        let mut rel = r.output.trim();
        if rel.is_empty() {
            rel = &dlog;
        }
        let mut log = rel.to_string();
        if loc && rel != "-" {
            log = d.join(rel).display().to_string();
        }
        let st = match (r.passed(), r.timed_out, r.expect_failed.as_deref()) {
            (true, _, _) => "pass".into(),
            (_, true, _) => "timeout".into(),
            (_, _, Some(m)) => format!("expect-failed ({m})"),
            _ => "fail".into(),
        };
        let code = r.exit_code.map_or_else(|| "none".into(), |c| c.to_string());
        let (nm, ms) = (&r.name, r.duration_ms);
        let _ = write!(o, "- `{nm}`: {st} (exit_code={code}, duration={ms}ms)");
        let _ = writeln!(o, " — cmd: `{cmd}`, log: `{log}`");
    }
    for c in decl.iter().filter(|c| chk.iter().all(|r| r.name != c.name)) {
        let _ = writeln!(o, "- `{}`: (none recorded) — cmd: `{}`", c.name, c.run);
    }
}

fn append_diff_stat(o: &mut String, s: &StudioState, d: &Path, id: &str, c: &str) {
    o.push_str("\n### Delivery diff stat\n");
    let Some(cfg) = local_git(s) else {
        o.push_str("- (git diff skipped: non-local or no-git studio)\n");
        return;
    };
    let specs = repo_slices(cfg, c);
    if specs.is_empty() {
        o.push_str("- (no commit range recorded)\n");
        return;
    }
    for (lbl, hint, raw) in specs {
        let Some((base, tip)) = split_range(raw) else {
            continue;
        };
        let hdr = lbl.map_or(String::new(), |l| format!("[{l}] "));
        let Some(repo) = repo_dir(d, hint, id, lbl, &[tip]) else {
            let _ = writeln!(o, "- {hdr}(commit objects unavailable locally)");
            continue;
        };
        let stat = stat_text(&repo, base, tip);
        let tr = stat.as_deref().map(str::trim);
        if let Some(t) = tr.filter(|t| !t.is_empty()) {
            if !hdr.is_empty() {
                let _ = writeln!(o, "- {hdr}`{raw}`:");
            }
            push_capped(o, t, 60);
        } else {
            let why = tr.map_or("git diff failed", |_| "empty diff");
            let _ = writeln!(o, "- {hdr}({why})");
        }
    }
}

fn git_delta(o: &mut String, s: &StudioState, d: &Path, id: &str, p: [&DeliveryRecord; 2]) {
    let [prev, cur] = p;
    let hdr = format!("## Rework delta (d{} -> d{})", prev.n, cur.n);
    let Some(c) = local_git(s) else {
        let _ = writeln!(o, "{hdr}\n");
        o.push_str("- (git delta skipped: non-local or no-git studio)\n");
        return;
    };
    let prev_s = repo_slices(c, &prev.commits);
    let mut any = false;
    for (lbl, hint, craw) in repo_slices(c, &cur.commits) {
        let Some((_, ctip)) = split_range(craw) else {
            continue;
        };
        let praw = prev_s.iter().find(|x| x.0 == lbl).map_or("", |x| x.2);
        let prev_r = split_range(praw);
        if !any {
            let mut sfx = String::new();
            if lbl.is_none() {
                sfx = match prev_r {
                    Some((_, pt)) => format!(": {pt}..{ctip}"),
                    None => format!(": {ctip}"),
                };
            }
            let _ = writeln!(o, "{hdr}{sfx}\n");
            any = true;
        }
        match (lbl, prev_r) {
            (Some(l), Some((_, pt))) => drop(writeln!(o, "### {l}: `{pt}..{ctip}`\n")),
            (Some(l), None) => drop(writeln!(o, "### {l} (new in d{}): `{craw}`\n", cur.n)),
            _ => {}
        }
        let shas: Vec<&str> = prev_r.into_iter().map(|(_, pt)| pt).chain([ctip]).collect();
        let Some(repo) = repo_dir(d, hint, id, lbl, &shas) else {
            o.push_str("Commit objects unavailable locally; diff skipped.\n");
            continue;
        };
        delta_member(o, &repo, prev.n, praw, craw);
    }
    if !any {
        let _ = writeln!(o, "{hdr}\n\n- (no comparable commit range)");
    }
}

fn delta_member(o: &mut String, repo: &Path, pn: u32, praw: &str, craw: &str) {
    let Some((cb, ctip)) = split_range(craw) else {
        return;
    };
    let Some((pb, ptip)) = split_range(praw) else {
        if let Some(st) = stat_text(repo, cb, ctip).filter(|s| !s.trim().is_empty()) {
            push_capped(o, &st, 60);
        }
        write_files(o, &changed_files(repo, cb, ctip), 0);
        return;
    };
    if git(repo, &["merge-base", "--is-ancestor", ptip, ctip]).is_some() {
        match stat_text(repo, Some(ptip), ctip) {
            Some(st) if !st.trim().is_empty() => push_capped(o, &st, 60),
            Some(_) => o.push_str("- (no file changes since prior delivery)\n"),
            None => {}
        }
        let ch = changed_files(repo, Some(ptip), ctip);
        let mut scope = changed_files(repo, pb, ptip);
        scope.extend(changed_files(repo, cb, ctip));
        write_files(o, &ch, scope.difference(&ch).count());
        return;
    }
    let _ = write!(o, "History rewritten since d{pn}: ");
    o.push_str("full commit range review required.\n");
    let (mut r1, mut r2) = (praw.trim().to_string(), craw.trim().to_string());
    if pb.is_none_or(|p| !has_commit(repo, p)) || cb.is_none_or(|c| !has_commit(repo, c)) {
        let mb = git(repo, &["merge-base", ptip, ctip]).unwrap_or_default();
        let m = mb.trim();
        (r1, r2) = (format!("{m}..{ptip}"), format!("{m}..{ctip}"));
    }
    if !r1.starts_with("..")
        && let Some(rd) = git(repo, &["range-diff", "--no-color", &r1, &r2])
        && !rd.trim().is_empty()
    {
        o.push_str("\n### Range diff\n");
        push_capped(o, &rd, 120);
    }
}

fn write_files(o: &mut String, ch: &BTreeSet<String>, unt: usize) {
    let _ = write!(o, "Changed files ({}), ", ch.len());
    let _ = writeln!(o, "untouched delivery files: {unt}\n");
    for f in ch.iter().take(40) {
        let _ = writeln!(o, "- `{f}`");
    }
    if ch.len() > 40 {
        let _ = writeln!(o, "- ... (+{} more)", ch.len() - 40);
    }
}

fn stat_text(repo: &Path, base: Option<&str>, tip: &str) -> Option<String> {
    match base.filter(|b| has_commit(repo, b)) {
        Some(b) => git(repo, &["diff", "--stat", &format!("{b}..{tip}")]),
        None => git(repo, &["show", "--stat", "--oneline", tip]),
    }
}

fn changed_files(repo: &Path, base: Option<&str>, tip: &str) -> BTreeSet<String> {
    let out = match base.filter(|b| has_commit(repo, b)) {
        Some(b) => git(repo, &["diff", "--name-only", &format!("{b}..{tip}")]),
        None => git(
            repo,
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                "--root",
                tip,
            ],
        ),
    };
    let s = out.unwrap_or_default();
    s.lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn append_open_findings(out: &mut String, state: &StudioState, tgt: &Task, pn: u32) {
    let _ = writeln!(out, "\n### Open findings from d{pn}");
    let mut list: Vec<&Finding> = Vec::new();
    for r in &tgt.reviews {
        if r.delivery == pn && r.verdict == Verdict::ChangesRequested {
            list.extend(&r.findings);
        }
    }
    for at in state.tasks.values() {
        if matches!(&at.audit_for, Some(a) if a.task == tgt.id && a.delivery == pn) {
            for v in &at.audit_verdicts {
                if v.verdict == AuditVerdict::ChangesRequested {
                    list.extend(&v.findings);
                }
            }
        }
    }
    if list.is_empty() {
        out.push_str("- (none)\n");
    }
    for f in list {
        let ev = f.evidence.as_ref().map(|e| e.display_line());
        let sfx = ev.map_or(String::new(), |e| format!(" [evidence: {e}]"));
        let _ = writeln!(out, "- [{:?}] {}: {}{sfx}", f.severity, f.id, f.summary);
    }
}

fn clean(s: &str) -> Option<&str> {
    let t = s.trim();
    (!t.is_empty() && !t.starts_with("(none")).then_some(t)
}

fn repo_slices<'a>(s: &'a StudioConfig, c: &'a str) -> Vec<(Option<&'a str>, &'a str, &'a str)> {
    let Some(t) = clean(c) else { return Vec::new() };
    if s.members.is_empty() {
        return vec![(None, &s.repo, t)];
    }
    t.split(',')
        .filter_map(|p| {
            let (l, r) = p.split_once(':')?;
            let os = OsStr::new(l.trim());
            let m = s
                .members
                .iter()
                .find(|m| Path::new(m).file_name() == Some(os))?;
            Some((Some(l.trim()), m.as_str(), r.trim()))
        })
        .collect()
}

fn split_range(raw: &str) -> Option<(Option<&str>, &str)> {
    let s = clean(raw)?;
    let Some((a, b)) = s.rsplit_once("..") else {
        return Some((None, s));
    };
    (!b.trim().is_empty()).then(|| ((!a.trim().is_empty()).then_some(a.trim()), b.trim()))
}

fn repo_dir(d: &Path, hint: &str, id: &str, lbl: Option<&str>, shas: &[&str]) -> Option<PathBuf> {
    let wt = match lbl {
        Some(l) => format!("work/{id}/{l}"),
        None => format!("work/{id}"),
    };
    for p in [hint, &wt] {
        let c = d.join(p);
        if !p.is_empty() && c.is_dir() && shas.iter().all(|s| has_commit(&c, s)) {
            return Some(c);
        }
    }
    None
}

fn has_commit(repo: &Path, rev: &str) -> bool {
    git(repo, &["cat-file", "-e", &format!("{rev}^{{commit}}")]).is_some()
}

fn git(repo: &Path, argv: &[&str]) -> Option<String> {
    let out = real_git_with_timeout(argv, &repo.to_string_lossy(), Duration::from_secs(5));
    (out.code == 0).then_some(out.stdout)
}

fn push_capped(out: &mut String, text: &str, max: usize) {
    out.push_str("```text\n");
    let mut lines = text.lines();
    for l in lines.by_ref().take(max) {
        let _ = writeln!(out, "{l}");
    }
    let rem = lines.count();
    if rem > 0 {
        let _ = writeln!(out, "... (+{rem} more lines)");
    }
    out.push_str("```\n");
}
