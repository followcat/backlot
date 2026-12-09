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
    append_checks(&mut out, s, t, p.delivery, del.map(|d| d.seq));
    append_diff_stat(&mut out, s, dir, &t.id, del.map_or("", |d| &d.commits));
    if !p.upstream_changes.is_empty() {
        out.push_str("\n### Recorded upstream changes\n");
        for ch in &p.upstream_changes {
            let df = ch.defect.as_deref();
            let tail = df.map_or(String::new(), |d| format!(" (defect {d})"));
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
    let c = s.studio.as_ref()?;
    (!c.no_git && c.machine.is_none()).then_some(c)
}

fn append_checks(o: &mut String, s: &StudioState, t: &Task, dn: u32, seq: Option<u64>) {
    o.push_str("### Stage checks\n");
    let decl = s.studio.as_ref().map_or(&[][..], |c| c.checks.as_slice());
    let chk: Vec<_> = t.checked_of(dn).collect();
    if chk.is_empty() {
        let ns: Vec<_> = decl.iter().map(|c| c.name.as_str()).collect();
        let d = ns.join(", ");
        let tail = (!d.is_empty()).then(|| format!("(none recorded; declared: {d})"));
        let msg = tail.as_deref().unwrap_or("(no stage checks declared)");
        let _ = writeln!(o, "- {msg}");
        return;
    }
    for r in &chk {
        let found = decl.iter().find(|c| c.name == r.name);
        let cmd = found.map_or("(unknown)", |c| &c.run);
        let dlog = seq.map_or_else(|| "-".into(), |q| log_rel(q, &r.name));
        let raw = r.output.trim();
        let log = if raw.is_empty() { &dlog } else { raw };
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
    for Slice(lbl, hint, raw, base, tip) in specs {
        let hdr = lbl.map_or(String::new(), |l| format!("[{l}] "));
        let Some(repo) = repo_dir(d, hint, id, lbl, &[tip]) else {
            let _ = writeln!(o, "- {hdr}(commit objects unavailable locally)");
            continue;
        };
        match stat_text(&repo, base, tip).as_deref().map(str::trim) {
            Some("") => drop(writeln!(o, "- {hdr}(empty diff)")),
            None => drop(writeln!(o, "- {hdr}(git diff failed)")),
            Some(t) => {
                if !hdr.is_empty() {
                    let _ = writeln!(o, "- {hdr}`{raw}`:");
                }
                push_capped(o, t, 60);
            }
        }
    }
}

fn git_delta(o: &mut String, s: &StudioState, d: &Path, id: &str, p: [&DeliveryRecord; 2]) {
    let [prev, cur] = p;
    let hdr = format!("## Rework delta (d{} -> d{})", prev.n, cur.n);
    let Some(c) = local_git(s) else {
        o.push_str(&hdr);
        o.push_str("\n\n- (git delta skipped: non-local or no-git studio)\n");
        return;
    };
    let cur_s = repo_slices(c, &cur.commits);
    if cur_s.is_empty() {
        let _ = writeln!(o, "{hdr}\n\n- (no comparable commit range)");
        return;
    }
    let prev_s = repo_slices(c, &prev.commits);
    if cur_s[0].0.is_some() {
        let _ = writeln!(o, "{hdr}\n");
    }
    for Slice(lbl, hint, craw, cb, ctip) in cur_s {
        let ps = prev_s.iter().find(|x| x.0 == lbl);
        match (lbl, ps) {
            (None, Some(x)) => drop(writeln!(o, "{hdr}: {}..{ctip}\n", x.4)),
            (None, None) => drop(writeln!(o, "{hdr}: {ctip}\n")),
            (Some(l), Some(x)) => drop(writeln!(o, "### {l}: `{}..{ctip}`\n", x.4)),
            (Some(l), None) => drop(writeln!(o, "### {l} (new in d{}): `{craw}`\n", cur.n)),
        }
        let shas: Vec<&str> = ps.into_iter().map(|x| x.4).chain([ctip]).collect();
        let Some(repo) = repo_dir(d, hint, id, lbl, &shas) else {
            o.push_str("Commit objects unavailable locally; diff skipped.\n");
            continue;
        };
        if let Some(Slice(_, _, praw, pb, ptip)) = ps.copied()
            && git(&repo, &["merge-base", "--is-ancestor", ptip, ctip]).is_none()
        {
            let _ = write!(o, "History rewritten since d{}: ", prev.n);
            o.push_str("full commit range review required.\n");
            let (mut r1, mut r2) = (praw.to_string(), craw.to_string());
            let miss = |x: Option<&str>| x.is_none_or(|r| !has_commit(&repo, r));
            if miss(pb) || miss(cb) {
                let mb = git(&repo, &["merge-base", ptip, ctip]).unwrap_or_default();
                let m = mb.trim();
                r1 = format!("{m}..{ptip}");
                r2 = format!("{m}..{ctip}");
            }
            if !r1.starts_with("..")
                && let Some(rd) = git(&repo, &["range-diff", "--no-color", &r1, &r2])
                && !rd.trim().is_empty()
            {
                o.push_str("\n### Range diff\n");
                push_capped(o, &rd, 120);
            }
            continue;
        }
        let b = ps.map_or(cb, |x| Some(x.4));
        match stat_text(&repo, b, ctip).as_deref().map(str::trim) {
            Some("") if ps.is_some() => o.push_str("- (no file changes since prior delivery)\n"),
            Some(st) if !st.is_empty() => push_capped(o, st, 60),
            _ => {}
        }
        let ch = changed_files(&repo, b, ctip);
        let unt = ps.map_or(0, |x| {
            let mut sc = changed_files(&repo, x.3, x.4);
            sc.extend(changed_files(&repo, cb, ctip));
            sc.difference(&ch).count()
        });
        let _ = write!(o, "Changed files ({}), ", ch.len());
        let _ = writeln!(o, "untouched delivery files: {unt}\n");
        for f in ch.iter().take(40) {
            let _ = writeln!(o, "- `{f}`");
        }
        if ch.len() > 40 {
            let _ = writeln!(o, "- ... (+{} more)", ch.len() - 40);
        }
    }
}

fn stat_text(repo: &Path, base: Option<&str>, tip: &str) -> Option<String> {
    match base.filter(|b| has_commit(repo, b)) {
        Some(b) => git(repo, &["diff", "--stat", &format!("{b}..{tip}")]),
        None => git(repo, &["show", "--stat", "--oneline", tip]),
    }
}

fn changed_files(repo: &Path, base: Option<&str>, tip: &str) -> BTreeSet<String> {
    let base_dt = "diff-tree --no-commit-id --name-only -r --root";
    let mut dt: Vec<&str> = base_dt.split(' ').collect();
    dt.push(tip);
    let out = match base.filter(|b| has_commit(repo, b)) {
        Some(b) => git(repo, &["diff", "--name-only", &format!("{b}..{tip}")]),
        None => git(repo, &dt),
    };
    let s = out.unwrap_or_default();
    let ls = s.lines().filter(|l| !l.is_empty());
    ls.map(str::to_owned).collect()
}

fn append_open_findings(o: &mut String, s: &StudioState, t: &Task, pn: u32) {
    let _ = writeln!(o, "\n### Open findings from d{pn}");
    let before = o.len();
    let is_aud = |a: &&Task| matches!(&a.audit_for, Some(x) if x.task == t.id && x.delivery == pn);
    let rv = t.reviews.iter();
    let r_fs = rv.filter(|r| r.delivery == pn && r.verdict == Verdict::ChangesRequested);
    let at = s.tasks.values().filter(is_aud);
    let av = at.flat_map(|a| &a.audit_verdicts);
    let a_req = av.filter(|v| v.verdict == AuditVerdict::ChangesRequested);
    let r_i = r_fs.flat_map(|r| &r.findings);
    let a_i = a_req.flat_map(|v| &v.findings);
    for f in r_i.chain(a_i) {
        let ev = f.evidence.as_ref().map(|e| e.display_line());
        let sfx = ev.map_or(String::new(), |e| format!(" [evidence: {e}]"));
        let _ = writeln!(o, "- [{:?}] {}: {}{sfx}", f.severity, f.id, f.summary);
    }
    if o.len() == before {
        o.push_str("- (none)\n");
    }
}

#[derive(Clone, Copy)]
struct Slice<'a>(Option<&'a str>, &'a str, &'a str, Option<&'a str>, &'a str);

fn repo_slices<'a>(s: &'a StudioConfig, c: &'a str) -> Vec<Slice<'a>> {
    if s.members.is_empty() {
        let t = c.trim();
        return range(t).map_or_else(Vec::new, |(b, tip)| vec![Slice(None, &s.repo, t, b, tip)]);
    }
    let one = |p: &'a str| {
        let (l, r) = p.split_once(':')?;
        let (l, raw) = (l.trim(), r.trim());
        let (b, tip) = range(raw)?;
        let f = |m: &&String| Path::new(m).file_name() == Some(OsStr::new(l));
        let m = s.members.iter().find(f)?;
        Some(Slice(Some(l), m, raw, b, tip))
    };
    c.split(',').filter_map(one).collect()
}

fn range(raw: &str) -> Option<(Option<&str>, &str)> {
    let s = Some(raw.trim()).filter(|t| !t.is_empty() && !t.starts_with("(none"))?;
    let (a, b) = s.rsplit_once("..").unwrap_or(("", s));
    (!b.trim().is_empty()).then(|| ((!a.trim().is_empty()).then_some(a.trim()), b.trim()))
}

fn repo_dir(d: &Path, hint: &str, id: &str, lbl: Option<&str>, shas: &[&str]) -> Option<PathBuf> {
    let wt = lbl.map_or_else(|| format!("work/{id}"), |l| format!("work/{id}/{l}"));
    let ok = |c: &PathBuf| c.is_dir() && shas.iter().all(|s| has_commit(c, s));
    let ds = [hint, &wt].into_iter().filter(|p| !p.is_empty());
    ds.map(|p| d.join(p)).find(ok)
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
    let mut ls = text.lines();
    let head = ls.by_ref().take(max);
    head.for_each(|l| _ = writeln!(out, "{l}"));
    let rem = ls.count();
    if rem > 0 {
        let _ = writeln!(out, "... (+{rem} more lines)");
    }
    out.push_str("```\n");
}
