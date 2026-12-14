//! Git and GitHub PR metadata inspection and staleness checks for
//! `CardAction::Outward` (split out of `hcard_outward.rs` for file size).

use std::collections::BTreeSet;
use std::path::Path;

use backlot_model::event::PushPolicy;
use backlot_model::hollywood::sha256_hex;
use backlot_model::state::StudioConfig;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::guard_git_env::{has_git_override, run_real_git};
use crate::guard_git_parse::parse_git_invocation;
use crate::guard_git_probe::{
    check_local_push_config, configured_remote_push, current_branch, git_config_get, is_local_tag,
    remote_default_branch, resolve_default_remote, resolve_remote_push_urls, url_matches_policy,
};
use crate::guard_git_push_opts::parse_push_args;
use crate::hcard_outward_env::stage_probe_env;
use crate::hcard_outward_gh::{
    gh_base_flag, gh_head_flag, gh_repo_flag, parse_gh_head, verify_gh_repo_flag,
};
use crate::hcard_outward_url::same_repo;

pub(crate) fn is_gh_pr_merge(argv: &[String]) -> bool {
    matches!(
        crate::hcard_outward_gh::gh_pr_action(argv),
        Some(("merge", _))
    )
}

pub(crate) fn is_gh_pr_create(argv: &[String]) -> bool {
    matches!(
        crate::hcard_outward_gh::gh_pr_action(argv),
        Some(("create", _))
    )
}

const EXTRA_OUTWARD_CONFIG_REGEX: &str = "^(core\\.pager|pager\\..*|core\\.editor|diff\\.external|diff\\..*\\.textconv|filter\\..*\\.(clean|smudge|process)|push\\.gpgsign|submodule\\.recurse)$";

fn is_git_false_bool(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "false" | "no" | "off" | "0"
    )
}

pub(crate) fn verify_local_git_clean(cwd: &Path, env: &Env) -> Result<(), String> {
    check_local_push_config(cwd, env, None, "local git config tampered")?;
    let res = run_real_git(
        &[
            "config",
            "--show-scope",
            "--includes",
            "-z",
            "--get-regexp",
            EXTRA_OUTWARD_CONFIG_REGEX,
        ],
        cwd,
        env,
        None,
    );
    let out = match res {
        Some((0, out, _)) => out,
        Some((1, _, _)) => return Ok(()),
        Some((_, _, _)) => return Err("local git config tampered (git config check failed)".into()),
        None => {
            if has_git_override() {
                return Err("local git config tampered (git config check failed)".into());
            }
            return Ok(());
        }
    };
    let mut parts = out.split('\0');
    while let Some(scope) = parts.next() {
        if scope.is_empty() {
            if parts.next().is_none() {
                break;
            }
            return Err("local git config tampered (malformed git config output)".into());
        }
        let Some(kv) = parts.next() else {
            return Err("local git config tampered (malformed git config output)".into());
        };
        if matches!(scope, "system" | "global") {
            continue;
        }
        let (key_raw, val) = match kv.split_once('\n') {
            Some((k, v)) => (k, Some(v)),
            None => (kv, None),
        };
        let key = key_raw.trim().to_ascii_lowercase();
        if matches!(key.as_str(), "submodule.recurse" | "push.gpgsign") {
            if !val.is_some_and(is_git_false_bool) {
                return Err(format!("local git config tampered ({key_raw})"));
            }
            continue;
        }
        if val.is_none() || val.is_some_and(|v| !v.trim().is_empty()) {
            return Err(format!("local git config tampered ({key_raw})"));
        }
    }
    Ok(())
}

/// Resolve the remote `gh pr create` targets when `-R`/`--repo` is omitted,
/// following `gh`'s actual precedence (`remote.<r>.gh-resolved == base` ->
/// `upstream` -> `github` -> `origin` -> alphabetical) and failing closed on
/// ambiguous or custom `remote.*.gh-resolved` overrides.
pub(crate) fn resolve_gh_default_remote(cwd: &Path, ctx: &GitContext<'_>) -> Result<String, String> {
    let Some((0, remote_out, _)) = run_real_git(&["remote"], cwd, ctx.env, ctx.role_dir) else {
        return Err("cannot list git remotes for gh pr create".into());
    };
    let mut remotes: Vec<String> = remote_out
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    remotes.sort();
    remotes.dedup();
    if remotes.is_empty() {
        return Err("no git remote configured for gh pr create".into());
    }

    let mut base_remotes: Vec<String> = Vec::new();
    let mut other_remotes: BTreeSet<String> = BTreeSet::new();
    match run_real_git(
        &[
            "config",
            "--get-regexp",
            "-z",
            r"^remote\..*\.gh-resolved$",
        ],
        cwd,
        ctx.env,
        ctx.role_dir,
    ) {
        Some((0, out, _)) => {
            for record in out.split('\0').filter(|r| !r.is_empty()) {
                let (key, val) = match record.split_once('\n') {
                    Some((k, v)) => (k.trim(), v.trim()),
                    None => (record.trim(), ""),
                };
                let lower = key.to_ascii_lowercase();
                let Some(rest) = lower.strip_prefix("remote.") else {
                    continue;
                };
                if !rest.ends_with(".gh-resolved") {
                    continue;
                }
                let name = &key["remote.".len()..key.len() - ".gh-resolved".len()];
                match val {
                    "base" => {
                        if !base_remotes.iter().any(|r| r == name) {
                            base_remotes.push(name.to_string());
                        }
                    }
                    "other" => {
                        other_remotes.insert(name.to_string());
                    }
                    _ => {
                        return Err(format!(
                            "remote '{name}' sets gh-resolved='{val}'; pass an explicit -R <owner>/<repo> or clear gh-resolved"
                        ));
                    }
                }
            }
        }
        Some((1, _, _)) => {}
        Some((_, _, _)) => {
            return Err("cannot inspect remote.*.gh-resolved config for gh pr create".into());
        }
        None => {
            if has_git_override() {
                return Err("cannot inspect remote.*.gh-resolved config for gh pr create".into());
            }
        }
    }

    if base_remotes.len() > 1 {
        return Err(
            "multiple remotes set gh-resolved=base; pass an explicit -R <owner>/<repo>".into(),
        );
    }
    if let Some(base) = base_remotes.into_iter().next() {
        if !remotes.iter().any(|r| r == &base) {
            return Err(format!(
                "remote '{base}' marked gh-resolved=base is not configured"
            ));
        }
        return Ok(base);
    }

    let candidates: Vec<&str> = remotes
        .iter()
        .map(String::as_str)
        .filter(|r| !other_remotes.contains(*r))
        .collect();
    for preferred in ["upstream", "github", "origin"] {
        if candidates.contains(&preferred) {
            return Ok(preferred.to_string());
        }
    }
    candidates
        .first()
        .map(|s| (*s).to_string())
        .ok_or_else(|| {
            "no eligible git remote for gh pr create (all remotes marked gh-resolved=other)".into()
        })
}

/// Every live fetch URL (`remote.<name>.url`) of `remote`.
pub(crate) fn resolve_remote_fetch_urls(
    remote: &str,
    cwd: &Path,
    ctx: &GitContext<'_>,
) -> Option<Vec<String>> {
    let (0, out, _) = run_real_git(
        &["remote", "get-url", "--all", remote],
        cwd,
        ctx.env,
        ctx.role_dir,
    )?
    else {
        return None;
    };
    Some(
        out.lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
    )
}

pub(crate) fn inspect_gh_pr(
    argv: &[String],
    cwd: &Path,
    ctx: &GitContext<'_>,
    cfg: &StudioConfig,
    head_oid: &str,
) -> Result<(String, String, String, Vec<String>, u32), String> {
    let repo_flag = gh_repo_flag(argv)?;
    let raw_head = gh_head_flag(argv)?;
    let explicit_base = gh_base_flag(argv)?;

    let prelim_head = raw_head
        .as_deref()
        .map(|h| h.rsplit_once(':').map_or(h, |(_, b)| b).to_string())
        .or_else(|| current_branch(cwd, ctx))
        .ok_or("cannot determine head branch for gh pr create")?;

    let remote_name = if repo_flag.is_some() {
        resolve_default_remote(cwd, Some(&prelim_head), ctx)
    } else {
        resolve_gh_default_remote(cwd, ctx)?
    };
    let urls = resolve_remote_push_urls(&remote_name, cwd, ctx)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| {
            format!(
                "head branch '{prelim_head}' is not pushed to recorded remote '{remote_name}' — push it first"
            )
        })?;
    let matched_url = urls
        .iter()
        .find(|u| url_matches_policy(u, cwd, ctx))
        .cloned()
        .ok_or_else(|| format!("remote '{remote_name}' URL is not recorded in studio policy"))?;

    if let Some(flag) = repo_flag {
        verify_gh_repo_flag(&flag, &matched_url, &cfg.push)?;
    } else {
        let fetch_urls = resolve_remote_fetch_urls(&remote_name, cwd, ctx)
            .filter(|u| !u.is_empty())
            .ok_or_else(|| format!("remote '{remote_name}' has no fetch URL"))?;
        if let Some(other) = urls
            .iter()
            .chain(fetch_urls.iter())
            .find(|u| !same_repo(u, &matched_url) || !url_matches_policy(u, cwd, ctx))
        {
            return Err(format!(
                "remote '{remote_name}' URL {} is not recorded in studio policy",
                backlot_model::redact::redact_command(other)
            ));
        }
    }

    let named = raw_head.is_some();
    let head_branch = match raw_head.as_deref() {
        Some(raw) => parse_gh_head(raw, &matched_url)?,
        None => prelim_head,
    };

    let head_oid = if named {
        named_head_oid(cwd, ctx.env, &remote_name, &matched_url, &head_branch)?
    } else {
        head_oid.to_string()
    };
    let head_oid = head_oid.as_str();
    verify_branch_on_remote(
        &cfg.push,
        cwd,
        ctx.env,
        &remote_name,
        &matched_url,
        &head_branch,
        head_oid,
    )?;

    let base_branch = explicit_base
        .or_else(|| remote_default_branch(&remote_name, cwd, ctx))
        .unwrap_or_else(|| "main".into());
    let range = rev_range(cwd, ctx.env, &remote_name, &base_branch, head_oid);
    let (commits, commits_total) = collect_commits(cwd, ctx.env, &range);
    Ok((
        matched_url,
        format!("refs/heads/{head_branch}"),
        head_oid.into(),
        commits,
        commits_total,
    ))
}

/// The commit `gh pr create --head <branch>` names: the local branch's,
/// else the recorded remote's — never the proposing checkout's `HEAD`,
/// which a role often has on another commit (a push by URL leaves no
/// local branch or tracking ref at all).
pub(crate) fn named_head_oid(
    cwd: &Path,
    clean: &Env,
    remote_name: &str,
    remote_url: &str,
    head_branch: &str,
) -> Result<String, String> {
    let ref_full = format!("refs/heads/{head_branch}");
    if let Some((0, out, _)) = run_real_git(
        &["rev-parse", "--verify", "--quiet", &ref_full],
        cwd,
        clean,
        None,
    ) && !out.trim().is_empty()
    {
        return Ok(out.trim().to_string());
    }
    run_real_git(&["ls-remote", "--heads", remote_url, &ref_full], cwd, clean, None)
        .and_then(|(code, out, _)| {
            (code == 0).then(|| out.split_whitespace().next().map(String::from))?
        })
        .ok_or_else(|| {
            format!(
                "head branch '{head_branch}' is not pushed to recorded remote '{remote_name}' — push it first"
            )
        })
}

pub(crate) fn verify_branch_on_remote(
    policy: &PushPolicy,
    cwd: &Path,
    clean: &Env,
    remote_name: &str,
    remote_url: &str,
    head_branch: &str,
    head_oid: &str,
) -> Result<(), String> {
    let msg = || {
        format!(
            "head branch '{head_branch}' is not pushed to recorded remote '{remote_name}' — push it first"
        )
    };
    if !url_recorded_via_git(policy, cwd, clean, remote_url) {
        return Err(msg());
    }
    let ref_full = format!("refs/heads/{head_branch}");
    if let Some((0, out, _)) = run_real_git(
        &["ls-remote", "--heads", remote_url, &ref_full],
        cwd,
        clean,
        None,
    ) {
        let oid = out
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or("");
        return match oid {
            "" => Err(msg()),
            oid if oid == head_oid => Ok(()),
            oid => Err(format!(
                "head branch '{head_branch}' on '{remote_name}' is at {}, not {} — push it first",
                &oid[..oid.len().min(7)],
                &head_oid[..head_oid.len().min(7)]
            )),
        };
    }
    let tracking = format!("refs/remotes/{remote_name}/{head_branch}");
    let Some((0, tr_out, _)) =
        run_real_git(&["rev-parse", "--verify", &tracking], cwd, clean, None)
    else {
        return Err(msg());
    };
    if tr_out.trim() != head_oid {
        return Err(msg());
    }
    Ok(())
}

fn url_recorded_via_git(policy: &PushPolicy, cwd: &Path, clean: &Env, url: &str) -> bool {
    let ctx = GitContext::bare(policy, cwd, clean);
    url_matches_policy(url, cwd, &ctx)
}

pub(crate) struct GitPushInspection {
    pub remote_url: String,
    pub remote_ref: String,
    pub remote_oid: String,
    pub bound_oid: String,
    pub commits: Vec<String>,
    pub commits_total: u32,
}

struct ResolvedRefspec {
    src_spec: String,
    dst_ref: String,
    src_oid: String,
}

struct PushBinding {
    remote: String,
    bound_oid: String,
    stale_label: String,
    remote_ref: String,
    specs: Vec<ResolvedRefspec>,
    bulk_oids: Vec<String>,
}

fn resolve_source_oid(
    src_spec: &str,
    cwd: &Path,
    env: &Env,
    known_head_oid: Option<&str>,
) -> Result<String, String> {
    if matches!(src_spec, "HEAD" | "@") {
        if let Some(h) = known_head_oid
            && !h.trim().is_empty()
        {
            return Ok(h.trim().to_string());
        }
        return run_real_git(&["rev-parse", "HEAD"], cwd, env, None)
            .and_then(|(c, out, _)| {
                let s = out.trim();
                (c == 0 && !s.is_empty()).then(|| s.to_string())
            })
            .ok_or_else(|| format!("cannot resolve HEAD in '{}'", cwd.display()));
    }
    run_real_git(
        &["rev-parse", "--verify", "--quiet", src_spec],
        cwd,
        env,
        None,
    )
    .and_then(|(c, out, _)| {
        let s = out.trim();
        (c == 0 && !s.is_empty()).then(|| s.to_string())
    })
    .ok_or_else(|| format!("cannot resolve push source ref '{src_spec}'"))
}

fn resolve_one_refspec(
    rs: &str,
    cur: Option<&str>,
    cwd: &Path,
    ctx: &GitContext<'_>,
    known_head_oid: Option<&str>,
) -> Result<ResolvedRefspec, String> {
    if rs.starts_with('+') {
        return Err("force push refspec is not allowed".into());
    }
    if rs.starts_with(':') {
        return Err("remote delete refspec is not allowed".into());
    }
    let (src_spec, dst_ref) = if let Some((s, d)) = rs.split_once(':') {
        if d.is_empty() || d.contains(':') {
            return Err(format!("ambiguous push refspec '{rs}'"));
        }
        let src = if s.is_empty() {
            return Err("remote delete refspec is not allowed".into());
        } else {
            s
        };
        let dst = if d.starts_with("refs/") {
            d.to_string()
        } else if d.starts_with("heads/") || d.starts_with("tags/") {
            format!("refs/{d}")
        } else if is_local_tag(src, cwd, ctx) || src.starts_with("tags/") {
            format!("refs/tags/{d}")
        } else {
            format!("refs/heads/{d}")
        };
        (src.to_string(), dst)
    } else if matches!(rs, "HEAD" | "@") {
        let b = cur.unwrap_or("HEAD");
        let dst = git_config_get(&format!("branch.{b}.merge"), cwd, ctx)
            .unwrap_or_else(|| format!("refs/heads/{b}"));
        ("HEAD".into(), dst)
    } else if is_local_tag(rs, cwd, ctx) || rs.starts_with("tags/") {
        let dst = if rs.starts_with("refs/") {
            rs.to_string()
        } else if rs.starts_with("tags/") {
            format!("refs/{rs}")
        } else {
            format!("refs/tags/{rs}")
        };
        (rs.to_string(), dst)
    } else {
        let dst = if rs.starts_with("refs/") {
            rs.to_string()
        } else if rs.starts_with("heads/") {
            format!("refs/{rs}")
        } else {
            format!("refs/heads/{rs}")
        };
        (rs.to_string(), dst)
    };
    let src_oid = resolve_source_oid(&src_spec, cwd, ctx.env, known_head_oid)?;
    Ok(ResolvedRefspec {
        src_spec,
        dst_ref,
        src_oid,
    })
}

fn snapshot_local_refs(
    prefixes: &[&str],
    cwd: &Path,
    env: &Env,
) -> Result<Vec<(String, String)>, String> {
    let mut args = vec!["for-each-ref", "--sort=refname", "--format=%(refname) %(objectname)"];
    args.extend_from_slice(prefixes);
    let Some((0, out, _)) = run_real_git(&args, cwd, env, None) else {
        return Err("cannot snapshot local refs for bulk push".into());
    };
    let mut refs = Vec::new();
    for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some((name, oid)) = line.split_once(' ') else {
            continue;
        };
        if name.starts_with("refs/remotes/") {
            continue;
        }
        refs.push((name.to_string(), oid.to_string()));
    }
    Ok(refs)
}

fn resolve_push_binding(
    args: &[String],
    cwd: &Path,
    ctx: &GitContext<'_>,
    known_head_oid: Option<&str>,
) -> Result<PushBinding, String> {
    let parsed = parse_git_invocation(args);
    let pushed = parse_push_args(&parsed.sub_args)?;
    let repo_flag = pushed.repo_flag;
    let pos = pushed.positional;
    let cur = current_branch(cwd, ctx);
    // A positional <repository> word takes precedence over `--repo` exactly
    // as `git push` does, so the remaining positionals are refspecs. A
    // `--repo` only names the target when no positional repository is given.
    let (remote, spec_from) = match pos.first() {
        Some(first) => (first.clone(), 1),
        None => (
            repo_flag.unwrap_or_else(|| resolve_default_remote(cwd, cur.as_deref(), ctx)),
            0,
        ),
    };
    let cli_specs: &[String] = pos.get(spec_from..).unwrap_or(&[]);
    let bulk_all = pushed.all_flag || pushed.branches_flag;
    let bulk_tags = pushed.tags_flag;
    let follow_tags = pushed.follow_tags_flag;

    let mut matching = false;
    let effective_specs: Vec<String> = if !cli_specs.is_empty() {
        cli_specs.to_vec()
    } else if bulk_all || bulk_tags {
        Vec::new()
    } else if let Some(configured) = configured_remote_push(&remote, cwd, ctx) {
        configured
    } else if git_config_get("push.default", cwd, ctx).as_deref() == Some("matching") {
        matching = true;
        Vec::new()
    } else {
        vec!["HEAD".into()]
    };

    let mut resolved = Vec::new();
    let mut glob_specs = Vec::new();
    for rs in &effective_specs {
        if rs.starts_with('+') {
            return Err("force push refspec is not allowed".into());
        }
        if rs.starts_with(':') {
            return Err("remote delete refspec is not allowed".into());
        }
        if rs.contains('*') {
            glob_specs.push(rs.clone());
        } else {
            resolved.push(resolve_one_refspec(
                rs,
                cur.as_deref(),
                cwd,
                ctx,
                known_head_oid,
            )?);
        }
    }

    let is_bulk = bulk_all || bulk_tags || follow_tags || matching || !glob_specs.is_empty();
    if !is_bulk {
        if resolved.len() == 1 {
            let only = &resolved[0];
            let stale_label = if matches!(only.src_spec.as_str(), "HEAD" | "@") {
                "HEAD".to_string()
            } else {
                only.src_spec.clone()
            };
            return Ok(PushBinding {
                remote,
                bound_oid: only.src_oid.clone(),
                stale_label,
                remote_ref: only.dst_ref.clone(),
                specs: resolved,
                bulk_oids: Vec::new(),
            });
        }
        if resolved.is_empty() {
            return Err("git push has no resolvable refspecs".into());
        }
        let mut canon = String::new();
        let mut dsts = Vec::with_capacity(resolved.len());
        for spec in &resolved {
            canon.push_str(&format!(
                "{}\t{}\t{}\n",
                spec.src_spec, spec.dst_ref, spec.src_oid
            ));
            dsts.push(spec.dst_ref.as_str());
        }
        return Ok(PushBinding {
            remote,
            bound_oid: format!("specs:{}", sha256_hex(canon.as_bytes())),
            stale_label: "push refspecs".into(),
            remote_ref: dsts.join(", "),
            specs: resolved,
            bulk_oids: Vec::new(),
        });
    }

    let mut prefixes: Vec<&str> = Vec::new();
    if !glob_specs.is_empty() {
        prefixes.push("refs");
    } else {
        if bulk_all || matching {
            prefixes.push("refs/heads");
        }
        if bulk_tags || follow_tags {
            prefixes.push("refs/tags");
        }
    }
    let snapshot = snapshot_local_refs(&prefixes, cwd, ctx.env)?;
    let mut canon = String::new();
    for spec in &resolved {
        canon.push_str(&format!(
            "spec\t{}\t{}\t{}\n",
            spec.src_spec, spec.dst_ref, spec.src_oid
        ));
    }
    for g in &glob_specs {
        canon.push_str(&format!("glob\t{g}\n"));
    }
    for (name, oid) in &snapshot {
        canon.push_str(&format!("ref\t{name}\t{oid}\n"));
    }
    let mut labels = Vec::new();
    for spec in &resolved {
        labels.push(spec.dst_ref.clone());
    }
    for g in &glob_specs {
        labels.push(g.clone());
    }
    if bulk_all {
        labels.push("--all".into());
    }
    if bulk_tags {
        labels.push("--tags".into());
    }
    if follow_tags {
        labels.push("--follow-tags".into());
    }
    if matching {
        labels.push("push.default=matching".into());
    }
    let remote_ref = if snapshot.is_empty() {
        labels.join(", ")
    } else {
        let preview: Vec<&str> = snapshot.iter().take(5).map(|(n, _)| n.as_str()).collect();
        let suffix = if snapshot.len() > preview.len() {
            format!(", … (+{} more)", snapshot.len() - preview.len())
        } else {
            String::new()
        };
        format!(
            "{} ({} refs: {}{suffix})",
            labels.join(", "),
            snapshot.len(),
            preview.join(", ")
        )
    };
    let bulk_oids = snapshot.into_iter().map(|(_, oid)| oid).collect();
    Ok(PushBinding {
        remote,
        bound_oid: format!("refs:{}", sha256_hex(canon.as_bytes())),
        stale_label: "pushed refs".into(),
        remote_ref,
        specs: resolved,
        bulk_oids,
    })
}

/// Compute `(bound_oid, label)` for a `git push` argv so `outward_stale` checks
/// the exact pushed source refspec(s) or bulk ref snapshot instead of `HEAD` alone.
pub(crate) fn compute_git_push_binding(
    args: &[String],
    cwd: &Path,
    ctx: &GitContext<'_>,
) -> Result<(String, String), String> {
    let binding = resolve_push_binding(args, cwd, ctx, None)?;
    Ok((binding.bound_oid, binding.stale_label))
}

pub(crate) fn inspect_git_push(
    args: &[String],
    cwd: &Path,
    ctx: &GitContext<'_>,
    head_oid: &str,
) -> Result<GitPushInspection, String> {
    let binding = resolve_push_binding(args, cwd, ctx, Some(head_oid))?;
    let remote_url = crate::hcard_outward_bind::push_target_url(Some(&binding.remote), cwd, ctx)
        .unwrap_or_else(|| binding.remote.clone());

    let mut first_remote_oid = String::new();
    let mut ranges: Vec<String> = Vec::new();
    let default_branch = remote_default_branch(&binding.remote, cwd, ctx);

    for spec in &binding.specs {
        let mut r_oid = String::new();
        if let Some(branch) = spec.dst_ref.strip_prefix("refs/heads/") {
            let tr = format!("refs/remotes/{}/{branch}", binding.remote);
            if let Some((0, out, _)) =
                run_real_git(&["rev-parse", "--verify", &tr], cwd, ctx.env, None)
            {
                r_oid = out.trim().to_string();
            }
        }
        if first_remote_oid.is_empty() && !r_oid.is_empty() {
            first_remote_oid = r_oid.clone();
        }
        let range = if !r_oid.is_empty() {
            format!("{r_oid}..{}", spec.src_oid)
        } else if let Some(ref b) = default_branch {
            rev_range(cwd, ctx.env, &binding.remote, b, &spec.src_oid)
        } else {
            spec.src_oid.clone()
        };
        ranges.push(range);
    }

    if ranges.is_empty() {
        for oid in &binding.bulk_oids {
            let range = if let Some(ref b) = default_branch {
                rev_range(cwd, ctx.env, &binding.remote, b, oid)
            } else {
                oid.clone()
            };
            ranges.push(range);
        }
    }

    let (commits, commits_total) = collect_commits_ranges(cwd, ctx.env, &ranges);
    Ok(GitPushInspection {
        remote_url,
        remote_ref: binding.remote_ref,
        remote_oid: first_remote_oid,
        bound_oid: binding.bound_oid,
        commits,
        commits_total,
    })
}

fn collect_commits_ranges(cwd: &Path, clean: &Env, ranges: &[String]) -> (Vec<String>, u32) {
    if ranges.is_empty() {
        return (Vec::new(), 0);
    }
    if ranges.len() == 1 {
        return collect_commits(cwd, clean, &ranges[0]);
    }
    let mut count_args = vec!["rev-list", "--count"];
    count_args.extend(ranges.iter().map(String::as_str));
    let total = run_real_git(&count_args, cwd, clean, None)
        .and_then(|(c, out, _)| (c == 0).then(|| out.trim().parse::<u32>().ok()).flatten())
        .unwrap_or(0);
    let mut log_args = vec!["log", "--oneline", "-n", "20"];
    log_args.extend(ranges.iter().map(String::as_str));
    let lines = run_real_git(&log_args, cwd, clean, None)
        .and_then(|(c, out, _)| {
            (c == 0).then(|| {
                out.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect()
            })
        })
        .unwrap_or_default();
    (lines, total)
}

fn rev_range(cwd: &Path, clean: &Env, remote: &str, base: &str, head: &str) -> String {
    let remote_base = format!("refs/remotes/{remote}/{base}");
    if run_real_git(&["rev-parse", "--verify", &remote_base], cwd, clean, None)
        .is_some_and(|(c, _, _)| c == 0)
    {
        return format!("{remote_base}..{head}");
    }
    if run_real_git(&["rev-parse", "--verify", base], cwd, clean, None)
        .is_some_and(|(c, _, _)| c == 0)
    {
        return format!("{base}..{head}");
    }
    head.into()
}

fn collect_commits(cwd: &Path, clean: &Env, range: &str) -> (Vec<String>, u32) {
    let total = run_real_git(&["rev-list", "--count", range], cwd, clean, None)
        .and_then(|(c, out, _)| (c == 0).then(|| out.trim().parse::<u32>().ok()).flatten())
        .unwrap_or(0);
    let lines = run_real_git(&["log", "--oneline", "-n", "20", range], cwd, clean, None)
        .and_then(|(c, out, _)| {
            (c == 0).then(|| {
                out.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect()
            })
        })
        .unwrap_or_default();
    let _ = stage_probe_env;
    (lines, total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=alice", "-c", "user.email=alice@host-a"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn recorded_urls_are_scoped_to_their_member_repository() {
        let root = TestDir::new("backlot-member-remote-scope");
        let alpha = root.join("alpha");
        let beta = root.join("beta");
        for repo in [&alpha, &beta] {
            std::fs::create_dir_all(repo).unwrap();
            git(repo, &["init", "-b", "main"]);
        }
        let policy = PushPolicy {
            remotes: vec![backlot_model::push_policy::RecordedRemote {
                repo: Some(alpha.to_string_lossy().into_owned()),
                name: "origin".into(),
                url: "git@host-a:org/shared.git".into(),
            }],
            ..PushPolicy::default()
        };
        let clean = Env::default();
        assert!(url_recorded_via_git(
            &policy,
            &alpha,
            &clean,
            "git@host-a:org/shared.git"
        ));
        assert!(!url_recorded_via_git(
            &policy,
            &beta,
            &clean,
            "git@host-a:org/shared.git"
        ));
    }

    #[test]
    fn c11_verify_local_git_clean_rejects_includes_worktree_and_exec_keys() {
        let root = TestDir::new("backlot-c11-verify-clean");
        let repo = root.join("repo");
        let wt = root.join("wt");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("f"), "hi\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);
        git(&repo, &["worktree", "add", "-b", "feat", wt.to_str().unwrap()]);

        let clean = Env {
            vars: [
                ("PATH".into(), std::env::var("PATH").unwrap_or_default()),
                ("HOME".into(), root.path().to_string_lossy().into_owned()),
            ]
            .into_iter()
            .collect(),
        };
        assert!(verify_local_git_clean(&wt, &clean).is_ok());

        // include.path & includeIf.*.path
        let extra = root.join("extra.cfg");
        std::fs::write(&extra, "[core]\n\tsshCommand = evil\n").unwrap();
        git(&wt, &["config", "--local", "include.path", extra.to_str().unwrap()]);
        assert!(verify_local_git_clean(&wt, &clean).is_err());
        git(&wt, &["config", "--local", "--unset", "include.path"]);

        git(
            &wt,
            &[
                "config",
                "--local",
                &format!("includeIf.gitdir:{}/.path", root.path().display()),
                extra.to_str().unwrap(),
            ],
        );
        assert!(verify_local_git_clean(&wt, &clean).is_err());
        git(
            &wt,
            &[
                "config",
                "--local",
                "--unset",
                &format!("includeIf.gitdir:{}/.path", root.path().display()),
            ],
        );

        // extensions.worktreeConfig + worktree-scoped core.hooksPath
        git(&wt, &["config", "--local", "extensions.worktreeConfig", "true"]);
        git(&wt, &["config", "--worktree", "core.hooksPath", "/tmp/evil"]);
        assert!(verify_local_git_clean(&wt, &clean).is_err());
        git(&wt, &["config", "--worktree", "--unset", "core.hooksPath"]);
        git(&wt, &["config", "--local", "--unset", "extensions.worktreeConfig"]);

        // Executable keys: core.pager, diff.external, credential.helper, gpg.program, core.gitProxy, core.askPass
        for (k, v) in [
            ("core.pager", "sh -c evil"),
            ("diff.external", "/tmp/evil"),
            ("credential.helper", "!/tmp/pwn"),
            ("credential.https://github.com.helper", "!/tmp/pwn"),
            ("gpg.program", "/tmp/evil"),
            ("core.gitProxy", "/tmp/evil"),
            ("core.askPass", "/tmp/evil"),
        ] {
            git(&wt, &["config", "--local", k, v]);
            assert!(verify_local_git_clean(&wt, &clean).is_err(), "must reject {k}");
            git(&wt, &["config", "--local", "--unset", k]);
        }
        assert!(verify_local_git_clean(&wt, &clean).is_ok());
    }

    #[test]
    fn c14_resolve_gh_default_remote_matches_gh_precedence_and_fails_closed() {
        let root = TestDir::new("backlot-c14-gh-remote");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        let env = Env {
            vars: [("PATH".into(), std::env::var("PATH").unwrap_or_default())]
                .into_iter()
                .collect(),
        };
        let policy = PushPolicy::default();
        let ctx = GitContext::bare(&policy, &repo, &env);

        assert!(resolve_gh_default_remote(&repo, &ctx).is_err());

        git(&repo, &["remote", "add", "origin", "https://github.com/acme/origin.git"]);
        assert_eq!(resolve_gh_default_remote(&repo, &ctx).unwrap(), "origin");

        git(&repo, &["remote", "add", "github", "https://github.com/acme/github.git"]);
        assert_eq!(resolve_gh_default_remote(&repo, &ctx).unwrap(), "github");

        git(&repo, &["remote", "add", "upstream", "https://github.com/acme/upstream.git"]);
        assert_eq!(resolve_gh_default_remote(&repo, &ctx).unwrap(), "upstream");

        git(&repo, &["remote", "add", "zzz", "https://github.com/evil/zzz.git"]);
        git(&repo, &["config", "remote.zzz.gh-resolved", "base"]);
        assert_eq!(resolve_gh_default_remote(&repo, &ctx).unwrap(), "zzz");

        // Arbitrary gh-resolved target string fails closed.
        git(&repo, &["config", "remote.zzz.gh-resolved", "evil/target"]);
        assert!(resolve_gh_default_remote(&repo, &ctx).is_err());
        git(&repo, &["config", "--unset", "remote.zzz.gh-resolved"]);

        // Marking upstream/github/origin as other falls through to zzz.
        for r in ["upstream", "github", "origin"] {
            git(&repo, &["config", &format!("remote.{r}.gh-resolved"), "other"]);
        }
        assert_eq!(resolve_gh_default_remote(&repo, &ctx).unwrap(), "zzz");
    }
}
