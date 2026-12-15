//! Git-aware outward guard classification, alias expansion, and
//! remote probing (push-perms spec §2.1, Holes 1 & 2).

use std::path::{Path, PathBuf};

use backlot_model::event::{PushPolicy, RecordedRemote};

use crate::cli::Env;
use crate::guard_git_env::{
    check_git_config_env, effective_cwd, is_blocked_config_key, normalize_resolve, path_inside,
    run_real_git, split_plain_alias,
};
use crate::guard_git_parse::{
    GitParsed, is_builtin_git_cmd, parse_git_invocation, rebuild_global_prefix,
};
use crate::guard_rules::{GuardVerdict, cap_command};

pub(crate) use crate::guard_git_push::classify_pre_push;

/// Context for classifying git and outward commands against the active studio's
/// `PushPolicy` and role work area.
#[derive(Debug, Clone)]
pub(crate) struct GitContext<'a> {
    pub policy: &'a PushPolicy,
    pub cwd: &'a Path,
    pub role_dir: Option<&'a Path>,
    pub work_area: Option<&'a Path>,
    pub repo_root: Option<&'a Path>,
    pub members: &'a [String],
    pub env: &'a Env,
    pub readonly: bool,
    pub studio: Option<&'a str>,
    pub audit_tasks: Option<&'a std::collections::BTreeSet<String>>,
    pub pending_supervision_tasks: Option<&'a std::collections::BTreeSet<String>>,
    pub permit_roots: &'a [PathBuf],
    pub readonly_roots: &'a [PathBuf],
    pub protected_paths: &'a [String],
    pub snapshot_error: Option<&'a str>,
    pub remote_role_key: Option<&'a str>,
    pub remote_hosts: std::collections::BTreeSet<String>,
    pub pending_init_dirs: Vec<(PathBuf, PathBuf)>,
}

impl<'a> GitContext<'a> {
    pub(crate) fn bare(policy: &'a PushPolicy, cwd: &'a Path, env: &'a Env) -> Self {
        Self {
            policy,
            cwd,
            role_dir: None,
            work_area: None,
            repo_root: None,
            members: &[],
            env,
            readonly: false,
            studio: None,
            audit_tasks: None,
            pending_supervision_tasks: None,
            permit_roots: &[],
            readonly_roots: &[],
            protected_paths: &[],
            snapshot_error: None,
            remote_role_key: None,
            remote_hosts: std::collections::BTreeSet::new(),
            pending_init_dirs: Vec::new(),
        }
    }

    pub(crate) fn from_info(
        info: &'a crate::guard::StudioGuardInfo,
        policy: &'a PushPolicy,
        cwd: &'a Path,
        env: &'a Env,
    ) -> Self {
        Self {
            policy,
            cwd,
            role_dir: info.role_dir.as_deref(),
            work_area: info.work_area.as_deref(),
            repo_root: info.repo_root.as_deref(),
            members: &info.members,
            env,
            readonly: info.readonly,
            studio: info.studio.as_deref(),
            audit_tasks: Some(&info.audit_tasks),
            pending_supervision_tasks: Some(&info.pending_supervision_tasks),
            permit_roots: &info.permit_roots,
            readonly_roots: &info.readonly_roots,
            protected_paths: &info.protected_paths,
            snapshot_error: info.snapshot_error.as_deref(),
            remote_role_key: info.remote_role_key.as_deref(),
            remote_hosts: info.remote_hosts.clone(),
            pending_init_dirs: Vec::new(),
        }
    }
}

/// Probe remote push URLs for the studio's bound repository (or workspace members).
pub(crate) fn probe_remotes(repo: &str, members: &[String], no_git: bool) -> Vec<RecordedRemote> {
    if no_git {
        return Vec::new();
    }
    if members.is_empty() {
        return probe_repo_remotes(Path::new(repo), None);
    }
    let mut out = Vec::new();
    for m in members {
        out.extend(probe_repo_remotes(Path::new(m), Some(m.clone())));
    }
    out
}

fn probe_repo_remotes(repo_dir: &Path, recorded_repo: Option<String>) -> Vec<RecordedRemote> {
    if !repo_dir.is_dir() || !crate::paths::is_git(repo_dir) {
        return Vec::new();
    }
    let env = Env::default();
    let Some((0, names, _)) = run_real_git(&["remote"], repo_dir, &env, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in names.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((0, urls, _)) = run_real_git(
            &["remote", "get-url", "--all", "--push", name],
            repo_dir,
            &env,
            None,
        ) {
            for url in urls.lines().map(str::trim).filter(|s| !s.is_empty()) {
                out.push(RecordedRemote {
                    repo: recorded_repo.clone(),
                    name: name.to_string(),
                    url: url.to_string(),
                });
            }
        }
    }
    out
}

fn allowed_roots(
    ctx: &GitContext<'_>,
    eff_cwd: &Path,
    read_only: bool,
) -> (Vec<PathBuf>, Vec<PathBuf>, bool) {
    let mut work_roots = Vec::new();
    let mut git_roots = Vec::new();
    for granted in ctx.permit_roots {
        let root = normalize_resolve(ctx.cwd, granted);
        work_roots.push(root.clone());
        git_roots.push(root);
    }
    let enforce_work = match ctx.work_area {
        Some(wa)
            if crate::guard_git_env::has_git_override()
                || wa.exists()
                || ctx.repo_root.is_some_and(|r| r.exists()) =>
        {
            let nwa = normalize_resolve(ctx.cwd, wa);
            work_roots.push(nwa.clone());
            git_roots.push(nwa.clone());
            if let Some(cmn) = common_dir_of(wa, ctx.env, ctx.role_dir) {
                git_roots.push(cmn);
            }
            if let Some(rr) = ctx.repo_root {
                let nrr = normalize_resolve(ctx.cwd, rr);
                git_roots.push(nrr.join(".git"));
            }
            for m in ctx.members {
                let nm = normalize_resolve(ctx.cwd, Path::new(m));
                git_roots.push(nm.join(".git"));
                if let Some(cmn) = common_dir_of(Path::new(m), ctx.env, ctx.role_dir) {
                    git_roots.push(cmn);
                }
            }
            if read_only {
                crate::guard_probes::add_studio_read_roots(ctx, &mut work_roots, &mut git_roots);
            }
            true
        }
        _ if ctx.role_dir.is_some() => {
            let ncwd = normalize_resolve(ctx.cwd, ctx.cwd);
            work_roots.push(ncwd.clone());
            git_roots.push(ncwd);
            if let Some(cmn) = common_dir_of(eff_cwd, ctx.env, ctx.role_dir) {
                git_roots.push(cmn);
            }
            if read_only {
                crate::guard_probes::add_studio_read_roots(ctx, &mut work_roots, &mut git_roots);
            }
            false
        }
        _ => false,
    };
    (work_roots, git_roots, enforce_work)
}

pub(crate) fn common_dir_of(dir: &Path, env: &Env, role_dir: Option<&Path>) -> Option<PathBuf> {
    if !crate::guard_git_env::has_git_override() && !dir.is_dir() {
        return None;
    }
    let mut clean_env = Env {
        vars: env.vars.clone(),
    };
    clean_env.vars.remove("GIT_DIR");
    clean_env.vars.remove("GIT_WORK_TREE");
    clean_env.vars.remove("GIT_COMMON_DIR");
    let (0, out, _) = run_real_git(
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        dir,
        &clean_env,
        role_dir,
    )?
    else {
        return None;
    };
    let p = Path::new(out.trim());
    if p.as_os_str().is_empty() {
        None
    } else {
        Some(normalize_resolve(dir, p))
    }
}

pub(crate) fn system_temp_root(ctx: &GitContext<'_>) -> PathBuf {
    let raw = ctx
        .env
        .get("TMPDIR")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("/tmp");
    normalize_resolve(ctx.cwd, Path::new(raw))
}

fn clean_git_dir_env(env: &Env) -> Env {
    let mut vars = env.vars.clone();
    vars.remove("GIT_DIR");
    vars.remove("GIT_WORK_TREE");
    vars.remove("GIT_COMMON_DIR");
    Env { vars }
}

fn parse_rev_parse_pair(out: &str, base: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut lines = out.lines().map(str::trim).filter(|s| !s.is_empty());
    let gd = lines.next()?;
    let cd = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    Some((
        normalize_resolve(base, Path::new(gd)),
        normalize_resolve(base, Path::new(cd)),
    ))
}

fn global_bare_dir(ctx: &GitContext<'_>, parsed: &GitParsed) -> Option<PathBuf> {
    if explicit_only_git_dir_raw(parsed, ctx.env).is_some() {
        return None;
    }
    let n = parsed.bare_c_dirs?;
    Some(normalize_resolve(
        ctx.cwd,
        &effective_cwd(ctx.cwd, &parsed.c_dirs[..n]),
    ))
}

fn selected_dirs(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
) -> Option<(Option<PathBuf>, PathBuf)> {
    let override_mode = crate::guard_git_env::has_git_override();
    let bare_dir = global_bare_dir(ctx, parsed);
    let probe_dir = if eff_cwd.is_dir() || override_mode {
        eff_cwd.to_path_buf()
    } else if let Some(exp) =
        explicit_git_dir_raw(parsed, ctx.env).map(|raw| normalize_resolve(eff_cwd, Path::new(raw)))
    {
        if exp.is_dir() {
            exp
        } else if exp.is_file() {
            exp.parent().filter(|p| p.is_dir())?.to_path_buf()
        } else {
            return None;
        }
    } else {
        bare_dir.as_ref().filter(|p| p.is_dir())?.clone()
    };
    let mut args = Vec::new();
    for gd in &parsed.git_dir_flags {
        args.extend([
            "--git-dir".to_string(),
            normalize_resolve(eff_cwd, Path::new(gd))
                .to_string_lossy()
                .into_owned(),
        ]);
    }
    if let Some(bd) = &bare_dir {
        args.extend(["--git-dir".to_string(), bd.to_string_lossy().into_owned()]);
    }
    if !override_mode
        && parsed.git_dir_flags.is_empty()
        && !eff_cwd.is_dir()
        && let Some(gd) = ctx.env.get("GIT_DIR").filter(|s| !s.is_empty())
    {
        args.extend([
            "--git-dir".to_string(),
            normalize_resolve(eff_cwd, Path::new(gd))
                .to_string_lossy()
                .into_owned(),
        ]);
    }
    for wt in &parsed.work_tree_flags {
        args.extend([
            "--work-tree".to_string(),
            normalize_resolve(eff_cwd, Path::new(wt))
                .to_string_lossy()
                .into_owned(),
        ]);
    }
    args.extend(["rev-parse".into(), "--path-format=absolute".into()]);
    if !override_mode {
        args.push("--git-dir".into());
    }
    args.push("--git-common-dir".into());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (0, out, _) = run_real_git(&refs, &probe_dir, ctx.env, ctx.role_dir)? else {
        return None;
    };
    if override_mode {
        let p = Path::new(out.trim());
        (!p.as_os_str().is_empty()).then(|| (None, normalize_resolve(&probe_dir, p)))
    } else {
        let (gd, cd) = parse_rev_parse_pair(&out, &probe_dir)?;
        Some((Some(gd), cd))
    }
}

pub(crate) const UNEXPANDED_CD_CWD: &str = "/__unexpanded_shell_var__";

fn init_target_raw(parsed: &GitParsed) -> Option<&str> {
    let takes_value = |a: &str| {
        matches!(
            a,
            "--template"
                | "--separate-git-dir"
                | "--object-format"
                | "--ref-format"
                | "--initial-branch"
                | "-b"
        )
    };
    let mut skip = false;
    let mut positional = false;
    for a in &parsed.sub_args {
        if skip {
            skip = false;
            continue;
        }
        if !positional && a == "--" {
            positional = true;
            continue;
        }
        if !positional && takes_value(a) {
            skip = true;
            continue;
        }
        if !positional && a.starts_with('-') {
            continue;
        }
        return Some(a.as_str());
    }
    None
}

fn init_target_dir(parsed: &GitParsed, eff_cwd: &Path) -> Option<PathBuf> {
    init_target_raw(parsed).map(|raw| normalize_resolve(eff_cwd, Path::new(raw)))
}

fn init_separate_git_dir_vals(parsed: &GitParsed) -> Vec<&str> {
    let mut vals = Vec::new();
    let mut i = 0;
    while i < parsed.sub_args.len() {
        let a = &parsed.sub_args[i];
        if a == "--" {
            break;
        }
        if matches!(
            a.as_str(),
            "-b" | "--initial-branch" | "--template" | "--object-format" | "--ref-format"
        ) {
            i += 2;
            continue;
        }
        if a == "--separate-git-dir" {
            if let Some(next) = parsed.sub_args.get(i + 1) {
                vals.push(next.as_str());
            }
            i += 2;
            continue;
        }
        if let Some(raw) = a.strip_prefix("--separate-git-dir=") {
            vals.push(raw);
        }
        i += 1;
    }
    vals
}

fn init_has_bare_flag(parsed: &GitParsed) -> bool {
    if parsed.bare_c_dirs.is_some() {
        return true;
    }
    let mut i = 0;
    while i < parsed.sub_args.len() {
        let a = &parsed.sub_args[i];
        if a == "--" {
            break;
        }
        if matches!(
            a.as_str(),
            "-b" | "--initial-branch"
                | "--template"
                | "--object-format"
                | "--ref-format"
                | "--separate-git-dir"
        ) {
            i += 2;
            continue;
        }
        if a == "--bare" {
            return true;
        }
        i += 1;
    }
    false
}

fn init_default_git_dir(ctx: &GitContext<'_>, parsed: &GitParsed, eff_cwd: &Path) -> PathBuf {
    if let Some(bare_dir) = global_bare_dir(ctx, parsed) {
        return bare_dir;
    }
    if let Some(dir) = init_target_dir(parsed, eff_cwd) {
        return if init_has_bare_flag(parsed) {
            normalize_resolve(eff_cwd, &dir)
        } else {
            normalize_resolve(eff_cwd, &dir.join(".git"))
        };
    }
    if init_has_bare_flag(parsed) {
        normalize_resolve(eff_cwd, eff_cwd)
    } else {
        normalize_resolve(eff_cwd, &eff_cwd.join(".git"))
    }
}

fn init_common_dir_fallback(ctx: &GitContext<'_>, parsed: &GitParsed, eff_cwd: &Path) -> PathBuf {
    let resolve = |raw: &str| normalize_resolve(eff_cwd, Path::new(raw));
    if let Some(raw) = explicit_git_dir_raw(parsed, ctx.env) {
        return resolve(raw);
    }
    if let Some(raw) = init_separate_git_dir_vals(parsed).last().copied() {
        return resolve(raw);
    }
    init_default_git_dir(ctx, parsed, eff_cwd)
}

pub(crate) fn has_unexpanded_shell_var(s: &str) -> bool {
    s.as_bytes().windows(2).any(|w| {
        w[0] == b'$'
            && (matches!(w[1], b'{' | b'(' | b'_' | b'@' | b'*') || w[1].is_ascii_alphanumeric())
    })
}

pub(crate) fn has_unsafe_path_token(s: &str) -> bool {
    s.starts_with('~') || s.contains('`') || has_unexpanded_shell_var(s)
}

fn role_scratch_root(ctx: &GitContext<'_>) -> Option<PathBuf> {
    ctx.role_dir
        .map(|r| normalize_resolve(ctx.cwd, &r.join("scratch")))
}

fn in_excluded_state_dir(ctx: &GitContext<'_>, path: &Path) -> bool {
    ["BACKLOT_STATE_DIR", "BACKLOT_MACHINE_BASE"]
        .into_iter()
        .filter_map(|var| {
            ctx.env
                .get(var)
                .filter(|v| !v.is_empty())
                .map(|raw| normalize_resolve(ctx.cwd, Path::new(raw)))
        })
        .any(|dir| path_inside(path, std::slice::from_ref(&dir)))
}

fn is_studio_common(ctx: &GitContext<'_>, common: &Path) -> bool {
    let mut studio_common = Vec::new();
    if let Some(work) = ctx.work_area {
        studio_common.push(common_dir_of(work, ctx.env, ctx.role_dir));
    }
    if let Some(root) = ctx.repo_root {
        studio_common.push(Some(normalize_resolve(ctx.cwd, &root.join(".git"))));
    }
    for member in ctx.members {
        studio_common.push(common_dir_of(Path::new(member), ctx.env, ctx.role_dir));
    }
    studio_common.into_iter().flatten().any(|dir| dir == common)
}

fn in_readonly_roots(ctx: &GitContext<'_>, path: &Path) -> bool {
    ctx.readonly_roots.iter().any(|r| {
        let nr = normalize_resolve(ctx.cwd, r);
        path_inside(path, std::slice::from_ref(&nr))
    })
}

fn throwaway_pair_root(ctx: &GitContext<'_>, neff: &Path, common: &Path) -> Option<PathBuf> {
    if in_readonly_roots(ctx, neff) || in_readonly_roots(ctx, common) {
        return None;
    }
    if let Some(scratch) = role_scratch_root(ctx) {
        let sref = std::slice::from_ref(&scratch);
        if path_inside(neff, sref) || path_inside(common, sref) {
            return (path_inside(neff, sref) && path_inside(common, sref)).then_some(scratch);
        }
    }
    let temp = system_temp_root(ctx);
    let tref = std::slice::from_ref(&temp);
    (path_inside(neff, tref)
        && path_inside(common, tref)
        && !in_excluded_state_dir(ctx, neff)
        && !in_excluded_state_dir(ctx, common))
    .then_some(temp)
}

fn init_work_target(ctx: &GitContext<'_>, parsed: &GitParsed, eff_cwd: &Path) -> PathBuf {
    let target = parsed
        .work_tree_flags
        .last()
        .map(String::as_str)
        .or_else(|| ctx.env.get("GIT_WORK_TREE").filter(|v| !v.is_empty()))
        .map(|raw| normalize_resolve(eff_cwd, Path::new(raw)))
        .or_else(|| {
            (parsed.subcmd.as_deref() == Some("init"))
                .then(|| init_target_dir(parsed, eff_cwd))
                .flatten()
        })
        .unwrap_or_else(|| eff_cwd.to_path_buf());
    normalize_resolve(ctx.cwd, &target)
}

const INIT_GIT_METADATA_MARKERS: &[&str] = &[
    "HEAD",
    "commondir",
    "gitdir",
    "objects",
    "refs",
    "config",
    "index",
    "packed-refs",
];

fn inspect_init_candidate(
    cand: &Path,
    probe_cwd: &Path,
    env: &Env,
    role_dir: Option<&Path>,
) -> Option<Vec<PathBuf>> {
    let cand_s = cand.to_string_lossy().into_owned();
    let clean = clean_git_dir_env(env);
    let args = [
        "--git-dir",
        cand_s.as_str(),
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    if crate::guard_git_env::has_git_override() {
        let (code, out, err) = run_real_git(&args, probe_cwd, &clean, role_dir)?;
        if code == 0 {
            let (gd, cd) = parse_rev_parse_pair(&out, probe_cwd)?;
            return Some(vec![cand.to_path_buf(), gd, cd]);
        }
        if code != 128 {
            return None;
        }
        let target = err
            .trim()
            .strip_prefix("fatal: not a git repository:")?
            .trim()
            .trim_matches('\'');
        if target.is_empty() {
            return None;
        }
        let np = normalize_resolve(probe_cwd, Path::new(target));
        return (np == cand).then(|| vec![cand.to_path_buf()]);
    }
    let meta = match std::fs::symlink_metadata(cand) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Some(vec![cand.to_path_buf()]);
        }
        Err(_) => return None,
    };
    let ftype = meta.file_type();
    if ftype.is_symlink() {
        return None;
    }
    if ftype.is_file() {
        let parent = cand.parent().filter(|p| p.is_dir())?;
        let (0, out, _) = run_real_git(&args, parent, &clean, role_dir)? else {
            return None;
        };
        let (gd, cd) = parse_rev_parse_pair(&out, parent)?;
        return Some(vec![cand.to_path_buf(), gd, cd]);
    }
    if ftype.is_dir() {
        if let Some((0, out, _)) = run_real_git(&args, cand, &clean, role_dir) {
            let (gd, cd) = parse_rev_parse_pair(&out, cand)?;
            return Some(vec![cand.to_path_buf(), gd, cd]);
        }
        let has_git_metadata = INIT_GIT_METADATA_MARKERS.iter().any(|m| {
            !matches!(
                std::fs::symlink_metadata(cand.join(m)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            )
        });
        return (!has_git_metadata).then(|| vec![cand.to_path_buf()]);
    }
    None
}

fn push_unique_path(out: &mut Vec<PathBuf>, path: PathBuf) {
    if !out.contains(&path) {
        out.push(path);
    }
}

fn resolve_flag_variants(
    out: &mut Vec<PathBuf>,
    raw: &str,
    eff_cwd: &Path,
    init_tdir: Option<&Path>,
) {
    let p = Path::new(raw);
    push_unique_path(out, normalize_resolve(eff_cwd, p));
    if let Some(tdir) = init_tdir
        && p.is_relative()
    {
        push_unique_path(out, normalize_resolve(tdir, p));
    }
}

fn has_symlink_in_tail(path: &Path, root: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

fn resolve_init_throwaway(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
) -> Option<(PathBuf, PathBuf)> {
    if ctx.snapshot_error.is_some() {
        return None;
    }
    let work = init_work_target(ctx, parsed, eff_cwd);
    let init_tdir = init_target_dir(parsed, eff_cwd);
    let mut work_targets = Vec::new();
    push_unique_path(&mut work_targets, work.clone());
    if let Some(tdir) = init_tdir.as_ref() {
        push_unique_path(&mut work_targets, tdir.clone());
    }
    for wt in parsed
        .work_tree_flags
        .iter()
        .map(String::as_str)
        .chain(ctx.env.get("GIT_WORK_TREE").filter(|s| !s.is_empty()))
    {
        resolve_flag_variants(&mut work_targets, wt, eff_cwd, init_tdir.as_deref());
    }

    let fallback = init_common_dir_fallback(ctx, parsed, eff_cwd);
    let sep = init_separate_git_dir_vals(parsed);
    let mut cands = Vec::new();
    push_unique_path(&mut cands, fallback.clone());
    for raw in parsed
        .git_dir_flags
        .iter()
        .map(String::as_str)
        .chain(ctx.env.get("GIT_DIR").filter(|s| !s.is_empty()))
        .chain(ctx.env.get("GIT_COMMON_DIR").filter(|s| !s.is_empty()))
        .chain(sep.iter().copied())
    {
        resolve_flag_variants(&mut cands, raw, eff_cwd, init_tdir.as_deref());
    }
    let explicit_only = explicit_only_git_dir_raw(parsed, ctx.env);
    if explicit_only.is_none() {
        push_unique_path(&mut cands, init_default_git_dir(ctx, parsed, eff_cwd));
        if global_bare_dir(ctx, parsed).is_some()
            && let Some(dir) = init_tdir.as_ref()
        {
            push_unique_path(&mut cands, normalize_resolve(eff_cwd, dir));
        }
    }
    if let Some(tdir) = init_tdir.as_ref() {
        let meta = if init_has_bare_flag(parsed) {
            tdir.clone()
        } else {
            tdir.join(".git")
        };
        push_unique_path(&mut cands, normalize_resolve(eff_cwd, &meta));
    }

    let probe_cwd = if crate::guard_git_env::has_git_override() {
        ctx.work_area.or(ctx.role_dir).unwrap_or(ctx.cwd)
    } else {
        ctx.cwd
    };
    let mut resolved_common = fallback.clone();
    let mut all_paths = Vec::new();
    for cand in cands {
        let paths = inspect_init_candidate(&cand, probe_cwd, ctx.env, ctx.role_dir)?;
        if cand == fallback
            && sep.is_empty()
            && let Some(last) = paths.last()
        {
            resolved_common = last.clone();
        }
        all_paths.extend(paths);
    }

    let override_mode = crate::guard_git_env::has_git_override();
    let root = throwaway_pair_root(ctx, &work, &resolved_common)?;
    for wt in &work_targets {
        if throwaway_pair_root(ctx, wt, &resolved_common).as_ref() != Some(&root)
            || (!override_mode && has_symlink_in_tail(wt, &root))
        {
            return None;
        }
    }
    for p in &all_paths {
        if throwaway_pair_root(ctx, &work, p).as_ref() != Some(&root)
            || (!override_mode && has_symlink_in_tail(p, &root))
            || is_studio_common(ctx, p)
        {
            return None;
        }
    }
    Some((root, resolved_common))
}

/// Return normalized `(work_dir, common_dir)` if `parsed` is a valid throwaway `git init`.
pub(crate) fn pending_init_pair(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
) -> Option<(PathBuf, PathBuf)> {
    if parsed.subcmd.as_deref() != Some("init") {
        return None;
    }
    let work = init_work_target(ctx, parsed, eff_cwd);
    let (_, common) = resolve_init_throwaway(ctx, parsed, eff_cwd)?;
    Some((work, common))
}

fn explicit_only_git_dir_raw<'a>(parsed: &'a GitParsed, env: &'a Env) -> Option<&'a str> {
    parsed
        .git_dir_flags
        .last()
        .map(String::as_str)
        .or_else(|| env.get("GIT_DIR").filter(|s| !s.is_empty()))
}

fn explicit_git_dir_raw<'a>(parsed: &'a GitParsed, env: &'a Env) -> Option<&'a str> {
    env.get("GIT_COMMON_DIR")
        .filter(|s| !s.is_empty())
        .or_else(|| explicit_only_git_dir_raw(parsed, env))
}

fn explicit_work_tree<'a>(parsed: &'a GitParsed, env: &'a Env) -> Option<&'a str> {
    parsed
        .work_tree_flags
        .last()
        .map(String::as_str)
        .or_else(|| env.get("GIT_WORK_TREE").filter(|s| !s.is_empty()))
}

fn is_bare_git_dir(ctx: &GitContext<'_>, common: &Path) -> bool {
    if !common.is_dir() {
        return false;
    }
    let common_s = common.to_string_lossy();
    matches!(
        run_real_git(
            &["--git-dir", &common_s, "rev-parse", "--is-bare-repository"],
            common,
            ctx.env,
            ctx.role_dir,
        ),
        Some((0, out, _)) if out.trim() == "true"
    )
}

fn pending_init_entry(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
    neff: &Path,
) -> Option<(PathBuf, PathBuf)> {
    if let Some(raw) = explicit_git_dir_raw(parsed, ctx.env) {
        let exp = normalize_resolve(eff_cwd, Path::new(raw));
        return ctx
            .pending_init_dirs
            .iter()
            .rev()
            .find(|(_, common)| *common == exp)
            .cloned();
    }
    ctx.pending_init_dirs
        .iter()
        .rev()
        .find(|(work, _)| path_inside(neff, std::slice::from_ref(work)))
        .cloned()
}

/// Whether this invocation is a throwaway repository operation under the
/// system temp dir or `<role_dir>/scratch`. Both work tree and common dir must
/// resolve inside the same throwaway root.
fn temp_repo_exception(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
) -> Option<PathBuf> {
    if ctx.snapshot_error.is_some() {
        return None;
    }
    if parsed.subcmd.as_deref() == Some("init") {
        return resolve_init_throwaway(ctx, parsed, eff_cwd).map(|(root, _)| root);
    }
    let neff = init_work_target(ctx, parsed, eff_cwd);
    let (git_dir, common, pending_bare) = match selected_dirs(ctx, parsed, eff_cwd) {
        Some((gd, cd)) => (gd, cd, false),
        None => {
            let (work, common) = pending_init_entry(ctx, parsed, eff_cwd, &neff)?;
            let is_bare = work == common;
            (None, common, is_bare)
        }
    };
    if let Some(gd) = &git_dir {
        throwaway_pair_root(ctx, gd, &common)?;
        if is_studio_common(ctx, gd) {
            return None;
        }
    }
    let root = throwaway_pair_root(ctx, &neff, &common).or_else(|| {
        let read_only = crate::guard_probes::is_read_only_git_cmd(parsed);
        (explicit_work_tree(parsed, ctx.env).is_none()
            && explicit_git_dir_raw(parsed, ctx.env).is_some()
            && (pending_bare || is_bare_git_dir(ctx, &common))
            && path_inside(&neff, &allowed_roots(ctx, eff_cwd, read_only).0))
        .then(|| throwaway_pair_root(ctx, &common, &common))
        .flatten()
    })?;
    (!is_studio_common(ctx, &common)).then_some(root)
}

fn check_flag_path_tokens(ctx: &GitContext<'_>, parsed: &GitParsed) -> Result<(), String> {
    let mut raw_tokens = parsed
        .c_dirs
        .iter()
        .chain(&parsed.work_tree_flags)
        .chain(&parsed.git_dir_flags)
        .map(String::as_str)
        .chain(ctx.env.get("GIT_WORK_TREE").filter(|s| !s.is_empty()))
        .chain(ctx.env.get("GIT_DIR").filter(|s| !s.is_empty()))
        .chain(ctx.env.get("GIT_COMMON_DIR").filter(|s| !s.is_empty()))
        .collect::<Vec<_>>();
    if parsed.subcmd.as_deref() == Some("init") {
        if let Some(t) = init_target_raw(parsed) {
            raw_tokens.push(t);
        }
        raw_tokens.extend(init_separate_git_dir_vals(parsed));
    }
    if raw_tokens.into_iter().any(has_unsafe_path_token) {
        return Err("git path outside work area".into());
    }
    Ok(())
}

fn check_wt_and_gd_roots(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
    work_roots: &[PathBuf],
    git_roots: &[PathBuf],
    temp_root: &mut dyn FnMut() -> Option<PathBuf>,
) -> Result<(), String> {
    let is_init = parsed.subcmd.as_deref() == Some("init");
    let init_tdir = is_init.then(|| init_target_dir(parsed, eff_cwd)).flatten();
    let mut wt_paths = Vec::new();
    for wt in parsed
        .work_tree_flags
        .iter()
        .map(String::as_str)
        .chain(ctx.env.get("GIT_WORK_TREE").filter(|s| !s.is_empty()))
    {
        resolve_flag_variants(&mut wt_paths, wt, eff_cwd, init_tdir.as_deref());
    }
    for np in wt_paths {
        if !path_inside(&np, work_roots) && !temp_root().is_some_and(|r| path_inside(&np, &[r])) {
            return Err("git path outside work area".into());
        }
    }
    let sep = if is_init {
        init_separate_git_dir_vals(parsed)
    } else {
        Vec::new()
    };
    let mut gd_paths = Vec::new();
    for gd in parsed
        .git_dir_flags
        .iter()
        .map(String::as_str)
        .chain(ctx.env.get("GIT_DIR").filter(|s| !s.is_empty()))
        .chain(ctx.env.get("GIT_COMMON_DIR").filter(|s| !s.is_empty()))
        .chain(sep)
    {
        resolve_flag_variants(&mut gd_paths, gd, eff_cwd, init_tdir.as_deref());
    }
    if let Some(bd) = global_bare_dir(ctx, parsed) {
        push_unique_path(&mut gd_paths, normalize_resolve(eff_cwd, &bd));
    }
    for np in gd_paths {
        if !path_inside(&np, git_roots) && !temp_root().is_some_and(|r| path_inside(&np, &[r])) {
            return Err("git path outside work area".into());
        }
    }
    Ok(())
}

fn check_diff_no_index_containment(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
    work_roots: &[PathBuf],
    git_roots: &[PathBuf],
) -> Result<(), String> {
    let mut diff_roots = work_roots.to_vec();
    diff_roots.extend_from_slice(git_roots);
    let mut writable_roots = allowed_roots(ctx, eff_cwd, false).0;
    if ctx.snapshot_error.is_none()
        && let Some(scratch) = role_scratch_root(ctx)
    {
        diff_roots.push(scratch.clone());
        writable_roots.push(scratch);
    }
    let output_allowed = |out: &str| {
        !has_unsafe_path_token(out)
            && (out == "/dev/null"
                || path_inside(&normalize_resolve(eff_cwd, Path::new(out)), &writable_roots))
    };
    let neff = normalize_resolve(ctx.cwd, eff_cwd);
    if !path_inside(&neff, &diff_roots) {
        return Err("git path outside work area".into());
    }
    let mut no_temp = || None;
    check_wt_and_gd_roots(ctx, parsed, eff_cwd, work_roots, git_roots, &mut no_temp)?;
    let mut after_dashdash = false;
    let mut skip_pattern = false;
    let mut output_next = false;
    for arg in &parsed.sub_args {
        let s = arg.as_str();
        if skip_pattern {
            skip_pattern = false;
            continue;
        }
        if output_next {
            output_next = false;
            if !output_allowed(s) {
                return Err("git path outside work area".into());
            }
            continue;
        }
        if !after_dashdash {
            if s == "--" {
                after_dashdash = true;
                continue;
            }
            if matches!(s, "-S" | "-G") {
                skip_pattern = true;
                continue;
            }
            if s == "--output" {
                output_next = true;
                continue;
            }
            if let Some(out) = s.strip_prefix("--output=") {
                if !output_allowed(out) {
                    return Err("git path outside work area".into());
                }
                continue;
            }
            if let Some(order) = s.strip_prefix("-O")
                && !order.is_empty()
            {
                if has_unsafe_path_token(order)
                    || !path_inside(&normalize_resolve(eff_cwd, Path::new(order)), &diff_roots)
                {
                    return Err("git path outside work area".into());
                }
                continue;
            }
            if s.starts_with('-') && s != "-" {
                continue;
            }
        }
        if s != "-"
            && s != "/dev/null"
            && (has_unsafe_path_token(s)
                || !path_inside(&normalize_resolve(eff_cwd, Path::new(s)), &diff_roots))
        {
            return Err("git path outside work area".into());
        }
    }
    Ok(())
}

fn check_containment(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
) -> Result<(), String> {
    let read_only = crate::guard_probes::is_read_only_git_cmd(parsed);
    let (work_roots, git_roots, enforce_cwd) = allowed_roots(ctx, eff_cwd, read_only);
    check_git_config_env(ctx.env, eff_cwd, ctx.role_dir, &work_roots)?;
    if work_roots.is_empty() {
        return Ok(());
    }
    check_flag_path_tokens(ctx, parsed)?;
    if crate::guard_git_parse::is_diff_no_index(parsed) {
        return check_diff_no_index_containment(ctx, parsed, eff_cwd, &work_roots, &git_roots);
    }
    let mut temp_cache = None;
    let mut temp_root = || {
        temp_cache
            .get_or_insert_with(|| temp_repo_exception(ctx, parsed, eff_cwd))
            .clone()
    };
    let neff = normalize_resolve(ctx.cwd, eff_cwd);
    if (enforce_cwd || !parsed.c_dirs.is_empty() || eff_cwd.starts_with(UNEXPANDED_CD_CWD))
        && !path_inside(&neff, &work_roots)
        && !path_inside(&neff, &git_roots)
        && temp_root().is_none()
    {
        return Err("git path outside work area".into());
    }
    if parsed.subcmd.as_deref() == Some("init")
        && let Some(tdir) = init_target_dir(parsed, eff_cwd)
        && !path_inside(&tdir, &work_roots)
        && !temp_root().is_some_and(|r| path_inside(&tdir, &[r]))
    {
        return Err("git path outside work area".into());
    }
    check_wt_and_gd_roots(
        ctx,
        parsed,
        eff_cwd,
        &work_roots,
        &git_roots,
        &mut temp_root,
    )
}

/// True when `snapshot_error` is set and the invocation redirects outside the
/// role's known work area via `-C`, `--work-tree`, or `--git-dir` (fail-closed
/// without trusting unknown repo/member/permit/temp roots).
fn snapshot_error_blocks_redirect(
    ctx: &GitContext<'_>,
    parsed: &GitParsed,
    eff_cwd: &Path,
) -> Option<String> {
    let err = ctx.snapshot_error?;
    if !has_git_path_redirect(parsed) {
        return None;
    }
    let Some(work) = ctx.work_area else {
        return Some(err.to_string());
    };
    let work_roots = [normalize_resolve(ctx.cwd, work)];
    let eff_norm = normalize_resolve(ctx.cwd, eff_cwd);
    if !path_inside(&eff_norm, &work_roots) {
        return Some(err.to_string());
    }
    for flag in parsed.work_tree_flags.iter().chain(&parsed.git_dir_flags) {
        let np = normalize_resolve(eff_cwd, Path::new(flag));
        if !path_inside(&np, &work_roots) {
            return Some(err.to_string());
        }
    }
    None
}

fn has_git_path_redirect(parsed: &GitParsed) -> bool {
    !parsed.c_dirs.is_empty()
        || !parsed.work_tree_flags.is_empty()
        || !parsed.git_dir_flags.is_empty()
}

/// The refusal rule for a blocked `-c` or `--config-env` override on a git
/// invocation, if any. `core.hooksPath` counts for every command, while push
/// keeps its broader full `-c`/`--config-env` refusal in
/// `guard_git_push::classify_push`. Plain `-c alias.*` stays allowed so
/// `lookup_alias` expands it and the expanded command is classified on the
/// next loop pass, whereas `-c alias.*=!...` shell aliases and `--config-env`
/// alias/blocked/malformed entries fail closed.
fn blocked_config_override(parsed: &GitParsed) -> Option<String> {
    let is_push = parsed.subcmd.as_deref() == Some("push");
    for (key, val) in &parsed.c_configs {
        let lower = key.trim().to_ascii_lowercase();
        if lower == "core.hookspath" {
            return Some("git hooksPath tampered".into());
        }
        if !is_push {
            if lower.starts_with("alias.") {
                if val.trim_start().starts_with('!') {
                    return Some(format!("git shell alias override (-c {key})"));
                }
                continue;
            }
            if is_blocked_config_key(key) {
                return Some(format!("git config override ({key})"));
            }
            if !val.is_empty() {
                let raw = format!("{key}={val}");
                if let Some(hit) = crate::guard_git_env::blocked_config_entry_key(&raw) {
                    if hit.eq_ignore_ascii_case("core.hooksPath") {
                        return Some("git hooksPath tampered".into());
                    }
                    if !hit.to_ascii_lowercase().starts_with("alias.") {
                        return Some(format!("git config override ({hit})"));
                    }
                }
            }
        }
    }
    for raw in &parsed.config_envs {
        // Git parses `--config-env=<name>=<envvar>` on the last `=`
        // (`strrchr`): subsection names may contain `=`, env names may not.
        let Some((key, env_name)) = raw.rsplit_once('=') else {
            if !is_push {
                return Some("malformed git --config-env override".into());
            }
            continue;
        };
        let key = key.trim();
        let env_name = env_name.trim();
        if key.is_empty() || env_name.is_empty() {
            if !is_push {
                return Some("malformed git --config-env override".into());
            }
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if lower == "core.hookspath" {
            return Some("git hooksPath tampered".into());
        }
        if !is_push && (lower.starts_with("alias.") || is_blocked_config_key(key)) {
            return Some(format!("git config override (--config-env {key})"));
        }
    }
    None
}

/// Fast path check for non-push `git` invocations: no ledger I/O when `true`.
pub(crate) fn is_fast_path(args: &[String], ctx: &GitContext<'_>) -> bool {
    let parsed = parse_git_invocation(args);
    if crate::guard_probes::is_benign_git_meta(args, &parsed, ctx.env)
        || crate::guard_probes::is_benign_rev_parse_probe(&parsed, ctx)
    {
        return true;
    }
    if parsed.exec_path_override
        || parsed.unknown_global_opt.is_some()
        || blocked_config_override(&parsed).is_some()
    {
        return false;
    }
    let eff = effective_cwd(ctx.cwd, &parsed.c_dirs);
    if crate::guard_machine::is_machine_role(ctx.env) && has_git_path_redirect(&parsed) {
        let inside_fast_work = ctx.work_area.is_some_and(|work| {
            let roots = [normalize_resolve(ctx.cwd, work)];
            path_inside(&normalize_resolve(ctx.cwd, &eff), &roots)
                && parsed
                    .work_tree_flags
                    .iter()
                    .chain(&parsed.git_dir_flags)
                    .all(|p| path_inside(&normalize_resolve(&eff, Path::new(p)), &roots))
        });
        if !inside_fast_work {
            return false;
        }
    }
    if check_containment(ctx, &parsed, &eff).is_err() {
        return false;
    }
    match parsed.subcmd.as_deref() {
        None => true,
        Some("push") => false,
        Some(_) => crate::guard_probes::is_read_only_git_cmd(&parsed),
    }
}

fn lookup_alias(
    sub: &str,
    parsed: &GitParsed,
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> Option<String> {
    let mut cmd_args: Vec<String> = Vec::new();
    for (k, v) in &parsed.c_configs {
        cmd_args.push("-c".into());
        if v.is_empty() {
            cmd_args.push(k.clone());
        } else {
            cmd_args.push(format!("{k}={v}"));
        }
    }
    cmd_args.extend(["config".into(), "--get".into(), format!("alias.{sub}")]);
    let refs: Vec<&str> = cmd_args.iter().map(String::as_str).collect();
    let (code, out, _) = run_real_git(&refs, eff_cwd, ctx.env, ctx.role_dir)?;
    (code == 0).then(|| out.trim_end_matches(['\r', '\n']).to_string())
}

/// Classify a `git <args...>` invocation (PATH shim / `agy` hook).
pub(crate) fn classify_git(
    args: &[String],
    ctx: &GitContext<'_>,
) -> (GuardVerdict, Vec<String>, PathBuf) {
    let raw_cmd = cap_command(&format!("git {}", args.join(" ")));
    let mut cur_args = args.to_vec();
    let mut via_alias: Option<String> = None;
    let mut depth = 0usize;

    loop {
        let parsed = parse_git_invocation(&cur_args);
        if depth == 0
            && (crate::guard_probes::is_benign_git_meta(&cur_args, &parsed, ctx.env)
                || crate::guard_probes::is_benign_rev_parse_probe(&parsed, ctx))
        {
            return (
                GuardVerdict::Allow,
                with_git_prefix(&cur_args),
                ctx.cwd.to_path_buf(),
            );
        }
        let eff = effective_cwd(ctx.cwd, &parsed.c_dirs);
        let pre_err = check_containment(ctx, &parsed, &eff)
            .err()
            .or_else(|| {
                parsed
                    .exec_path_override
                    .then(|| "git exec-path override".into())
            })
            .or_else(|| {
                parsed
                    .unknown_global_opt
                    .as_ref()
                    .map(|opt| format!("unknown git global option ({opt})"))
            })
            .or_else(|| blocked_config_override(&parsed))
            .or_else(|| snapshot_error_blocks_redirect(ctx, &parsed, &eff));
        if let Some(rule) = pre_err {
            return (
                GuardVerdict::Refuse {
                    command: raw_cmd,
                    rule: with_alias(rule, via_alias.as_deref()),
                },
                with_git_prefix(&cur_args),
                eff,
            );
        }
        let Some(sub) = parsed.subcmd.clone() else {
            return (GuardVerdict::Allow, with_git_prefix(&cur_args), eff);
        };
        if let Err(rule) = crate::protected_guard::check_git_protected_args(
            &sub,
            &parsed.sub_args,
            &eff,
            ctx.work_area,
            ctx.protected_paths,
        ) {
            return (
                GuardVerdict::Refuse {
                    command: raw_cmd,
                    rule: with_alias(rule.into(), via_alias.as_deref()),
                },
                with_git_prefix(&cur_args),
                eff,
            );
        }
        if sub == "push" {
            if let Some(err) = ctx.snapshot_error {
                return (
                    GuardVerdict::Refuse {
                        command: raw_cmd,
                        rule: with_alias(err.into(), via_alias.as_deref()),
                    },
                    with_git_prefix(&cur_args),
                    eff,
                );
            }
            if ctx.readonly {
                return (
                    GuardVerdict::Refuse {
                        command: raw_cmd,
                        rule: with_alias(
                            "readonly role cannot run git writes".into(),
                            via_alias.as_deref(),
                        ),
                    },
                    with_git_prefix(&cur_args),
                    eff,
                );
            }
            let verdict = crate::guard_git_push::classify_push(
                &parsed,
                &eff,
                ctx,
                &raw_cmd,
                via_alias.as_deref(),
            );
            return (verdict, with_git_prefix(&cur_args), eff);
        }
        if crate::guard_git_parse::is_blocked_git_transport_cmd(&sub) {
            return (
                GuardVerdict::Refuse {
                    command: raw_cmd,
                    rule: with_alias(
                        format!("git transport/plumbing command refused ({sub})"),
                        via_alias.as_deref(),
                    ),
                },
                with_git_prefix(&cur_args),
                eff,
            );
        }
        if is_builtin_git_cmd(&sub) {
            if let Some(err) = ctx.snapshot_error
                && !crate::guard_probes::is_read_only_git_cmd(&parsed)
            {
                return (
                    GuardVerdict::Refuse {
                        command: raw_cmd,
                        rule: with_alias(err.into(), via_alias.as_deref()),
                    },
                    with_git_prefix(&cur_args),
                    eff,
                );
            }
            if ctx.readonly && !crate::guard_probes::is_read_only_git_cmd(&parsed) {
                return (
                    GuardVerdict::Refuse {
                        command: raw_cmd,
                        rule: with_alias(
                            "readonly role cannot run git writes".into(),
                            via_alias.as_deref(),
                        ),
                    },
                    with_git_prefix(&cur_args),
                    eff,
                );
            }
            if let Some(audit_rule) = audit_integration_refusal(&sub, &parsed.sub_args, &eff, ctx) {
                return (
                    GuardVerdict::Refuse {
                        command: raw_cmd,
                        rule: with_alias(audit_rule, via_alias.as_deref()),
                    },
                    with_git_prefix(&cur_args),
                    eff,
                );
            }
            return (GuardVerdict::Allow, with_git_prefix(&cur_args), eff);
        }
        let Some(alias_val) = lookup_alias(&sub, &parsed, &eff, ctx) else {
            if let Some(err) = ctx.snapshot_error {
                return (
                    GuardVerdict::Refuse {
                        command: raw_cmd,
                        rule: with_alias(err.into(), via_alias.as_deref()),
                    },
                    with_git_prefix(&cur_args),
                    eff,
                );
            }
            if ctx.readonly {
                return (
                    GuardVerdict::Refuse {
                        command: raw_cmd,
                        rule: with_alias(
                            "readonly role allows read-only git commands only".into(),
                            via_alias.as_deref(),
                        ),
                    },
                    with_git_prefix(&cur_args),
                    eff,
                );
            }
            return (GuardVerdict::Allow, with_git_prefix(&cur_args), eff);
        };
        let alias_name = via_alias.get_or_insert_with(|| sub.clone()).clone();
        let trimmed = alias_val.trim_start();
        if let Some(shell_body) = trimmed.strip_prefix('!') {
            return classify_shell_alias(
                shell_body,
                &parsed.sub_args,
                &eff,
                ctx,
                &raw_cmd,
                &alias_name,
            );
        }
        depth += 1;
        if depth > 4 {
            return (
                GuardVerdict::Refuse {
                    command: raw_cmd,
                    rule: format!("git alias recursion limit via alias '{alias_name}'"),
                },
                with_git_prefix(&cur_args),
                eff,
            );
        }
        let Ok(expanded) = split_plain_alias(trimmed) else {
            return (
                GuardVerdict::Refuse {
                    command: raw_cmd,
                    rule: format!("unparseable git alias via alias '{alias_name}'"),
                },
                with_git_prefix(&cur_args),
                eff,
            );
        };
        let mut rebuilt = rebuild_global_prefix(&parsed);
        rebuilt.extend(expanded);
        rebuilt.extend(parsed.sub_args);
        cur_args = rebuilt;
    }
}

fn strip_rev_suffix(s: &str) -> &str {
    let cut = s
        .find(['^', '~', ':'])
        .into_iter()
        .chain(s.find("@{"))
        .min();
    match cut {
        Some(idx) => &s[..idx],
        None => s,
    }
}

fn is_hex_oid(s: &str) -> bool {
    s.len() >= 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn resolve_commit_oid(rev: &str, eff_cwd: &Path, ctx: &GitContext<'_>) -> Option<String> {
    let spec = format!("{rev}^{{commit}}");
    let (0, out, _) = run_real_git(
        &["rev-parse", "--verify", "--quiet", &spec],
        eff_cwd,
        ctx.env,
        ctx.role_dir,
    )?
    else {
        return None;
    };
    let oid = out.trim();
    is_hex_oid(oid).then(|| oid.to_ascii_lowercase())
}

fn format_integration_refusal(task: &str, is_audit: bool) -> String {
    if is_audit {
        format!("audit/readonly task '{task}' cannot be merged or integrated")
    } else {
        format!("task '{task}' is pending supervision and cannot be merged or integrated yet")
    }
}

fn audit_integration_refusal(
    sub: &str,
    sub_args: &[String],
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
) -> Option<String> {
    if !matches!(sub, "merge" | "rebase" | "cherry-pick") {
        return None;
    }
    let studio = ctx.studio?;
    let audit_empty = ctx.audit_tasks.is_none_or(|s| s.is_empty());
    let sup_empty = ctx.pending_supervision_tasks.is_none_or(|s| s.is_empty());
    if audit_empty && sup_empty {
        return None;
    }
    let prefix = format!("backlot/{studio}/");
    let mut rev_parts: Vec<&str> = Vec::new();
    // Revs that name a deliverable task's own branch. A readonly audit
    // branch starts at the delivery end and often carries no commit of
    // its own, so its tip equals the delivery's commit; naming the
    // delivery branch must still merge it.
    let mut delivery_revs: Vec<&str> = Vec::new();
    for arg in sub_args {
        if arg.starts_with('-') {
            continue;
        }
        for part in arg.split("..") {
            let norm = part.trim_start_matches(['.', '^']);
            if norm.is_empty() {
                continue;
            }
            rev_parts.push(norm);
            let base = strip_rev_suffix(norm);
            let stripped = base
                .strip_prefix("refs/heads/")
                .or_else(|| base.strip_prefix("heads/"))
                .or_else(|| {
                    base.strip_prefix("refs/remotes/")
                        .or_else(|| base.strip_prefix("remotes/"))
                        .and_then(|s| s.split_once('/').map(|(_, r)| r))
                })
                .unwrap_or(base);
            let branch = stripped.strip_prefix("origin/").unwrap_or(stripped);
            if let Some(task) = branch.strip_prefix(&prefix) {
                if ctx.audit_tasks.is_some_and(|s| s.contains(task)) {
                    return Some(format_integration_refusal(task, true));
                }
                if ctx
                    .pending_supervision_tasks
                    .is_some_and(|s| s.contains(task))
                {
                    return Some(format_integration_refusal(task, false));
                }
                delivery_revs.push(norm);
            }
        }
    }
    if rev_parts.is_empty() || (!eff_cwd.is_dir() && !crate::guard_git_env::has_git_override()) {
        return None;
    }
    let head_oid = resolve_commit_oid("HEAD", eff_cwd, ctx);
    let mut blocked_tips: Vec<(String, &str, bool)> = Vec::new();
    let blocked_iter = ctx
        .audit_tasks
        .into_iter()
        .flat_map(|s| s.iter().map(|t| (t.as_str(), true)))
        .chain(
            ctx.pending_supervision_tasks
                .into_iter()
                .flat_map(|s| s.iter().map(|t| (t.as_str(), false))),
        );
    for (task, is_audit) in blocked_iter {
        let ref_name = format!("refs/heads/{prefix}{task}");
        let Some(tip) = resolve_commit_oid(&ref_name, eff_cwd, ctx) else {
            continue;
        };
        if head_oid.is_some()
            && run_real_git(
                &["merge-base", "--is-ancestor", &tip, "HEAD"],
                eff_cwd,
                ctx.env,
                ctx.role_dir,
            )
            .is_some_and(|(code, _, _)| code == 0)
        {
            continue;
        }
        blocked_tips.push((tip, task, is_audit));
    }
    if blocked_tips.is_empty() {
        return None;
    }
    for part in rev_parts {
        if part == "HEAD" || part == "@" {
            continue;
        }
        let Some(oid) = resolve_commit_oid(part, eff_cwd, ctx) else {
            continue;
        };
        if let Some((_, task, is_audit)) = blocked_tips.iter().find(|(tip, _, _)| *tip == oid) {
            // The named rev is a deliverable task branch and the tip it
            // shares belongs to a readonly audit that starts at that
            // delivery: merging the delivery is not merging the audit.
            // A pending-supervision tip still refuses — that delivery
            // is not supervised yet, whoever aliases it.
            if *is_audit && delivery_revs.contains(&part) {
                continue;
            }
            return Some(format_integration_refusal(task, *is_audit));
        }
    }
    None
}

fn classify_shell_alias(
    shell_body: &str,
    sub_args: &[String],
    eff_cwd: &Path,
    ctx: &GitContext<'_>,
    raw_cmd: &str,
    alias_name: &str,
) -> (GuardVerdict, Vec<String>, PathBuf) {
    if ctx.readonly {
        return (
            GuardVerdict::Refuse {
                command: raw_cmd.to_string(),
                rule: with_alias(
                    "readonly role cannot run shell git alias".into(),
                    Some(alias_name),
                ),
            },
            with_git_prefix(sub_args),
            eff_cwd.to_path_buf(),
        );
    }
    if !sub_args.is_empty() && shell_body.contains('$') {
        return (
            GuardVerdict::Refuse {
                command: raw_cmd.to_string(),
                rule: with_alias(
                    "shell git alias with positional arguments cannot be verified".into(),
                    Some(alias_name),
                ),
            },
            with_git_prefix(sub_args),
            eff_cwd.to_path_buf(),
        );
    }
    let mut line = shell_body.to_string();
    if !sub_args.is_empty() {
        let quoted: Vec<String> = sub_args
            .iter()
            .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
            .collect();
        line.push(' ');
        line.push_str(&quoted.join(" "));
    }
    let mut alias_ctx = ctx.clone();
    alias_ctx.cwd = eff_cwd;
    let m = crate::guard_shell::classify_command_line_with_ctx(&line, &alias_ctx);
    let verdict = match m.verdict {
        GuardVerdict::Allow => GuardVerdict::Allow,
        GuardVerdict::Card { rule, .. } => GuardVerdict::Card {
            command: raw_cmd.to_string(),
            rule: with_alias(rule, Some(alias_name)),
        },
        GuardVerdict::RemoteCard { hosts, .. } => GuardVerdict::RemoteCard {
            hosts,
            command: raw_cmd.to_string(),
        },
        GuardVerdict::Refuse { rule, .. } => GuardVerdict::Refuse {
            command: raw_cmd.to_string(),
            rule: with_alias(rule, Some(alias_name)),
        },
    };
    let argv = if m.argv.is_empty() {
        with_git_prefix(sub_args)
    } else {
        m.argv
    };
    (verdict, argv, eff_cwd.to_path_buf())
}

fn with_git_prefix(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len() + 1);
    out.push("git".into());
    out.extend(args.iter().cloned());
    out
}

pub(crate) fn with_alias(rule: String, alias: Option<&str>) -> String {
    match alias {
        Some(a) if !rule.contains(&format!("alias '{a}'")) => format!("{rule} via alias '{a}'"),
        _ => rule,
    }
}
