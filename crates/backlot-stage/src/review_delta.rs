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
    let studio = s.studio.as_ref();
    let del = t.deliveries.iter().find(|d| d.n == p.delivery);
    let decl = studio.map_or(&[][..], |cfg| cfg.checks.as_slice());
    append_checks(&mut out, t, p.delivery, decl, del.map(|d| d.seq));
    append_diff_stat(&mut out, studio, dir, &t.id, del.map_or("", |d| &d.commits));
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
    git_delta(&mut out, s.studio.as_ref(), d, &t.id, [prev, cur]);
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

fn append_checks(out: &mut String, tgt: &Task, n: u32, decl: &[CheckDecl], seq: Option<u64>) {
    out.push_str("### Stage checks\n");
    let chk: Vec<_> = tgt.checked_of(n).collect();
    if chk.is_empty() {
        let names: Vec<_> = decl.iter().map(|c| c.name.as_str()).collect();
        if names.is_empty() {
            out.push_str("- (no stage checks declared)\n");
        } else {
            let _ = writeln!(out, "- (none recorded; declared: {})", names.join(", "));
        }
        return;
    }
    for r in &chk {
        let c = decl.iter().find(|c| c.name == r.name);
        let cmd = c.map_or("(unknown)", |c| &c.run);
        let dlog = seq.map_or_else(|| "-".into(), |s| log_rel(s, &r.name));
        let o = r.output.trim();
        let log = if o.is_empty() { &dlog } else { o };
        let es = r.expect_failed.as_deref();
        let exp = es.map(|m| format!("expect-failed ({m})"));
        let st = match (r.passed(), r.timed_out, exp.as_deref()) {
            (true, _, _) => "pass",
            (_, true, _) => "timeout",
            (_, _, Some(e)) => e,
            _ => "fail",
        };
        let code = r.exit_code.map_or_else(|| "none".into(), |c| c.to_string());
        let (nm, ms) = (&r.name, r.duration_ms);
        let _ = write!(out, "- `{nm}`: {st} (exit_code={code}, duration={ms}ms)");
        let _ = writeln!(out, " — cmd: `{cmd}`, log: `{log}`");
    }
    for d in decl.iter().filter(|d| chk.iter().all(|r| r.name != d.name)) {
        let _ = writeln!(out, "- `{}`: (none recorded) — cmd: `{}`", d.name, d.run);
    }
}

fn append_diff_stat(out: &mut String, s: Option<&StudioConfig>, dir: &Path, id: &str, c: &str) {
    out.push_str("\n### Delivery diff stat\n");
    let Some(cfg) = s.filter(|c| !c.no_git && c.machine.is_none()) else {
        out.push_str("- (git diff skipped: non-local or no-git studio)\n");
        return;
    };
    let specs = repo_slices(cfg, c);
    if specs.is_empty() {
        out.push_str("- (no commit range recorded)\n");
        return;
    }
    for (label, hint, raw) in specs {
        let Some((base, tip)) = split_range(raw) else {
            continue;
        };
        let hdr = label.map_or(String::new(), |l| format!("[{l}] "));
        let Some(repo) = resolve_repo(dir, hint, id, &[tip]) else {
            let _ = writeln!(out, "- {hdr}(commit objects unavailable locally)");
            continue;
        };
        let stat = match base.filter(|b| has_commit(&repo, b)) {
            Some(b) => git(&repo, &["diff", "--stat", &format!("{b}..{tip}")]),
            None => git(&repo, &["show", "--stat", "--oneline", tip]),
        };
        let trimmed = stat.as_deref().map(str::trim);
        if let Some(t) = trimmed.filter(|t| !t.is_empty()) {
            if !hdr.is_empty() {
                let _ = writeln!(out, "- {hdr}`{raw}`:");
            }
            push_capped(out, t, 60);
        } else {
            let why = trimmed.map_or("git diff failed", |_| "empty diff");
            let _ = writeln!(out, "- {hdr}({why})");
        }
    }
}

fn git_delta(o: &mut String, s: Option<&StudioConfig>, d: &Path, k: &str, p: [&DeliveryRecord; 2]) {
    let [prev, cur] = p;
    let hdr = format!("## Rework delta (d{} -> d{})", prev.n, cur.n);
    let Some(c) = s.filter(|c| !c.no_git && c.machine.is_none()) else {
        let _ = writeln!(o, "{hdr}\n");
        o.push_str("- (git delta skipped: non-local or no-git studio)\n");
        return;
    };
    let prev_s = repo_slices(c, &prev.commits);
    let mut any = false;
    for (label, hint, craw) in repo_slices(c, &cur.commits) {
        let praw = prev_s.iter().find(|x| x.0 == label).map_or("", |x| x.2);
        let (Some((cb, ctip)), Some((pb, ptip))) = (split_range(craw), split_range(praw)) else {
            continue;
        };
        if !any {
            let sfx = label.map_or_else(|| format!(": {ptip}..{ctip}"), |_| String::new());
            let _ = writeln!(o, "{hdr}{sfx}\n");
            any = true;
        }
        if let Some(l) = label {
            let _ = writeln!(o, "### {l}: `{ptip}..{ctip}`\n");
        }
        let Some(repo) = resolve_repo(d, hint, k, &[ptip, ctip]) else {
            o.push_str("Commit objects unavailable locally; diff skipped.\n");
            continue;
        };
        let delta = format!("{ptip}..{ctip}");
        if git(&repo, &["merge-base", "--is-ancestor", ptip, ctip]).is_some() {
            if let Some(st) = git(&repo, &["diff", "--stat", &delta]) {
                if st.trim().is_empty() {
                    o.push_str("- (no file changes since prior delivery)\n");
                } else {
                    push_capped(o, &st, 60);
                }
            }
            let ch_s = git(&repo, &["diff", "--name-only", &delta]).unwrap_or_default();
            let tot_s = git(&repo, &["ls-tree", "-r", "--name-only", ctip]).unwrap_or_default();
            let ch: BTreeSet<_> = ch_s.lines().filter(|l| !l.is_empty()).collect();
            let tot = tot_s.lines();
            let unt = tot.filter(|l| !l.is_empty() && !ch.contains(l)).count();
            let _ = write!(o, "Changed files ({}), ", ch.len());
            let _ = writeln!(o, "untouched tracked files: {unt}\n");
            for f in ch.iter().take(40) {
                let _ = writeln!(o, "- `{f}`");
            }
            if ch.len() > 40 {
                let _ = writeln!(o, "- ... (+{} more)", ch.len() - 40);
            }
            continue;
        }
        let _ = write!(o, "History rewritten since d{}: ", prev.n);
        o.push_str("full commit range review required.\n");
        let (mut r1, mut r2) = (praw.trim().to_string(), craw.trim().to_string());
        if pb.is_none_or(|p| !has_commit(&repo, p)) || cb.is_none_or(|c| !has_commit(&repo, c)) {
            let mb = git(&repo, &["merge-base", ptip, ctip]).unwrap_or_default();
            let m = mb.trim();
            (r1, r2) = (format!("{m}..{ptip}"), format!("{m}..{ctip}"));
        }
        if !r1.starts_with("..")
            && let Some(rd) = git(&repo, &["range-diff", "--no-color", &r1, &r2])
            && !rd.trim().is_empty()
        {
            o.push_str("\n### Range diff\n");
            push_capped(o, &rd, 120);
        }
    }
    if !any {
        let _ = writeln!(o, "{hdr}\n\n- (no comparable commit range)");
    }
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
    let ms = &s.members;
    t.split(',')
        .filter_map(|p| {
            let (l, r) = p.split_once(':')?;
            let os = OsStr::new(l.trim());
            let m = ms.iter().find(|m| Path::new(m).file_name() == Some(os))?;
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

fn resolve_repo(dir: &Path, hint: &str, id: &str, shas: &[&str]) -> Option<PathBuf> {
    for p in [hint, &format!("work/{id}")] {
        let c = dir.join(p);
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
