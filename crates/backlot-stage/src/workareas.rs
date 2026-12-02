//! Actor work areas (D10): a pure plan over an injected git runner,
//! so tests record calls and production shells out to `git`.
//!
//! The studio repo must be a git work tree. The director works in
//! `<studio dir>/work/integration` on `backlot/<studio>/integration`,
//! branched from the repo's `HEAD`; an actor on task `<t>` works in
//! `<studio dir>/work/<t>` on `backlot/<studio>/<t>`, branched from
//! the integration branch's current tip. Producer and writer stay in
//! the repo. Every step is idempotent: an existing worktree or
//! branch is reused, so a recast continues on top and a reopened
//! person keeps their folder. Worktrees stay after a task closes —
//! reopening needs them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use backlot_model::state::{StudioState, actor_task};

use crate::reconcile::{RoleKind, Start};

/// The git seam and the production runner live in `gitcmd` (bounded);
/// re-exported here so every work-area caller keeps one path.
pub use crate::gitcmd::{GitOut, GitRun, real_git};

/// Reserved studio id refused on `--machine` because `<state>/backlot/remote/bin`
/// holds the machine's shared `backlot` executable (B4 slice 8).
pub(crate) const RESERVED_MACHINE_STUDIO: &str = "bin";

/// The shared bin dir for one machine's `backlot` binary:
/// `<state>/backlot/remote/bin` beside the per-studio bases `…/remote/<studio>/`.
pub(crate) fn machine_bin_dir(state: &str) -> String {
    let state = state.trim_end_matches('/');
    format!("{state}/backlot/remote/bin")
}

/// The machine's shared `backlot` executable path (`…/remote/bin/backlot`).
pub(crate) fn machine_bin_path(state: &str) -> String {
    format!("{}/backlot", machine_bin_dir(state))
}

/// Derive `<machine state>/backlot/remote/bin/backlot` from a studio's
/// machine base `<machine state>/backlot/remote/<studio>/`.
pub(crate) fn machine_bin_for_base(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    match Path::new(trimmed).parent() {
        Some(remote_dir) if !remote_dir.as_os_str().is_empty() && remote_dir != Path::new("/") => {
            remote_dir
                .join("bin")
                .join("backlot")
                .to_string_lossy()
                .into_owned()
        }
        _ => format!("{trimmed}/bin/backlot"),
    }
}

/// The machine base a machine studio keeps its work areas, role dirs,
/// hooks and prompts under (B4 decision 1). `state` is the machine's
/// `$XDG_STATE_HOME` (or `$HOME/.local/state`), `studio` the ledger's
/// name: `<state>/backlot/remote/<studio>/`. The trailing separator keeps
/// it concatenable with a relative part.
pub(crate) fn machine_base(state: &str, studio: &str) -> String {
    let state = state.trim_end_matches('/');
    format!("{state}/backlot/remote/{studio}/")
}

/// The `machine.exec` that finds a machine's state dir: one `sh -c` over
/// `$XDG_STATE_HOME`, falling back to `$HOME/.local/state`, and nothing
/// else — no other input, the audit's rule (B4 §1.8). `printf %s` writes
/// the resolved value with no trailing newline, so the answer needs no
/// trimming beyond what the caller does.
pub(crate) fn state_dir_sh() -> &'static str {
    r#"printf %s "${XDG_STATE_HOME:-$HOME/.local/state}""#
}

/// The base a machine studio records from the state dir's answer. An
/// empty answer or a nonzero exit is an error the caller reports.
pub(crate) fn machine_base_from(state_dir: &str, studio: &str) -> Result<String, AreaFail> {
    if studio == RESERVED_MACHINE_STUDIO {
        return Err(AreaFail::Git(
            "studio name 'bin' is reserved for machine studios (shared binary dir .../remote/bin)"
                .into(),
        ));
    }
    let state = state_dir.trim();
    if state.is_empty() {
        return Err(AreaFail::Git("the machine's state dir was empty".into()));
    }
    Ok(machine_base(state, studio))
}

/// Whether a bound path is already a git URL rather than a path on some
/// machine: a scheme (`https://`, `ssh://`, `git://`, `file://`) or the
/// scp-like `git@host:path` form.
pub(crate) fn is_git_url(repo: &str) -> bool {
    repo.contains("://") || (repo.contains('@') && repo.contains(':'))
}

/// The source a machine studio clones from (B4 slice 4, decision 7).
///
/// A machine studio binds a **hub** path but clones on the machine, where
/// that path usually does not exist. So the hub resolves the source first:
///
/// - a URL is used as given;
/// - a hub git repository is replaced by its `remote.origin.url` (a bare
///   remote, `ssh`, `https` — whatever the person fetched it from);
/// - a hub git repository with **no** origin is refused, clearly;
/// - a path that is not a git repository on the hub is passed through
///   unchanged — it is taken to be a path on the machine.
///
/// The check runs real `git` on the hub (`git -C <repo> rev-parse` and
/// `remote get-url`), never on the machine.
pub(crate) fn resolve_clone_source(repo: &str) -> Result<String, AreaFail> {
    if is_git_url(repo) {
        return Ok(repo.to_string());
    }
    let inside = real_git(&["-C", repo, "rev-parse", "--is-inside-work-tree"], ".");
    if inside.code != 0 || inside.stdout.trim() != "true" {
        // Not a hub repository: a path on the machine, used as given.
        return Ok(repo.to_string());
    }
    let origin = real_git(&["-C", repo, "remote", "get-url", "origin"], ".");
    let url = origin.stdout.trim();
    if origin.code != 0 || url.is_empty() {
        return Err(AreaFail::Git(format!(
            "machine studio needs a repo with an origin, or a path on the machine ({repo} has no `origin`)"
        )));
    }
    Ok(url.to_string())
}

/// A clean clone of `--repo` — a path on the machine or a git URL — into
/// `<machine base>/repo`, made once (decision 7; a studio never binds the
/// person's working checkout). An existing clone is reused; a directory
/// there that is not a repository is refused, never removed.
///
/// `git` runs every step, on the machine through the caller's remote
/// runner. Reuse requires the target to be a repository's **own top
/// level** (`rev-parse --show-toplevel` equal to the target as the
/// machine spells it) — `--is-inside-work-tree` alone is also true for an
/// empty `<base>/repo` under a parent repository (a home directory under
/// git, say), which must not be mistaken for the clone. A target that is
/// not a top level is cloned into (git refuses a non-empty target, which
/// the error line names).
pub(crate) fn ensure_clone(
    git: &mut GitRun<'_>,
    source: &str,
    dir: &str,
) -> Result<String, AreaFail> {
    let target = format!("{}/repo", dir.trim_end_matches('/'));
    let top = git(&["-C", &target, "rev-parse", "--show-toplevel"], &target);
    if top.code == 0 && top.stdout.trim() == target {
        return Ok(target);
    }
    let clone = git(&["clone", source, &target], "/");
    match clone.code {
        0 => Ok(target),
        _ => Err(AreaFail::Git(err_line(&clone))),
    }
}

/// Which work area a role needs.
#[derive(Debug, Clone, PartialEq)]
pub enum Area {
    /// Producer and writer: the user's repo itself, no git needed.
    Repo,
    /// The director: `work/integration` on `backlot/<s>/integration`.
    Integration,
    /// An actor: `work/<task>` on `backlot/<s>/<task>`.
    Task(String),
}

/// The attention `ensure` failure records.
#[derive(Debug, Clone, PartialEq)]
pub enum AreaFail {
    /// The studio repo is not a git work tree.
    NotGit,
    /// A git command failed; detail is its first stderr line.
    Git(String),
}

/// Which work area a start needs — the pure `Start` → [`Area`] map.
pub fn area_of(start: &Start) -> Area {
    match start.kind {
        RoleKind::Director => Area::Integration,
        RoleKind::Actor => Area::Task(
            start
                .task
                .clone()
                .or_else(|| actor_task(&start.role).map(String::from))
                .unwrap_or_else(|| start.role.clone()),
        ),
        RoleKind::Producer | RoleKind::Writer | RoleKind::Supervisor => Area::Repo,
    }
}

/// The folder a role's terminal is expected to run in — the same
/// path `ensure` produces, without the git calls. The delivery gate
/// and the trust-dialog check compare against it. A studio bound
/// with no git shares the bound path between every role (D10).
pub fn role_dir(dir: &Path, repo: &str, role: &str, no_git: bool) -> PathBuf {
    if no_git {
        return PathBuf::from(repo);
    }
    match role {
        "director" => dir.join("work").join("integration"),
        _ => match actor_task(role) {
            Some(task) => dir.join("work").join(task),
            None => PathBuf::from(repo),
        },
    }
}

/// stderr's most useful line — a timeout first (the actionable
/// `git timed out after …`), then the `fatal:`/`error:` when git
/// prints one (progress noise like `Preparing worktree` comes first),
/// else the first non-blank line as before.
pub(crate) fn err_line(out: &GitOut) -> String {
    out.stderr
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("git timed out after"))
        .or_else(|| {
            out.stderr
                .lines()
                .map(str::trim)
                .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        })
        .or_else(|| out.stderr.lines().map(str::trim).find(|l| !l.is_empty()))
        .map(String::from)
        .unwrap_or_else(|| format!("exit {}", out.code))
}

fn fail_on(out: &GitOut) -> Result<(), AreaFail> {
    match out.code {
        0 => Ok(()),
        _ => Err(AreaFail::Git(err_line(out))),
    }
}

/// Whether `git worktree remove` failed because git refuses worktrees
/// containing submodules (`fatal: working trees containing submodules
/// cannot be moved or removed`).
fn is_submodule_worktree_error(out: &GitOut) -> bool {
    out.stderr
        .contains("working trees containing submodules cannot be moved or removed")
}

/// Whether a failed plain `git worktree remove` should retry once with
/// `--force`: either the worktree root has a `.gitmodules` file (so
/// localized git messages still retry) or git emitted its English
/// submodule-refusal message.
fn should_retry_submodule_remove(worktree: &str, out: &GitOut) -> bool {
    Path::new(worktree).join(".gitmodules").is_file() || is_submodule_worktree_error(out)
}

/// Remove a linked worktree via `git worktree remove`.
///
/// Passes `--force` up front only when `dirty` is true (after the
/// caller's `--force` gate). When a clean worktree fails plain removal
/// and either `.gitmodules` is present at the worktree root or git
/// reports submodules, retries once with `--force`.
pub(crate) fn remove_worktree(
    git: &mut GitRun<'_>,
    repo: &str,
    worktree: &str,
    dirty: bool,
) -> GitOut {
    let mut argv = vec!["-C", repo, "worktree", "remove"];
    if dirty {
        argv.push("--force");
    }
    argv.push(worktree);
    let out = git(&argv, repo);
    if !dirty && out.code != 0 && should_retry_submodule_remove(worktree, &out) {
        return git(
            &["-C", repo, "worktree", "remove", "--force", worktree],
            repo,
        );
    }
    out
}

/// `worktree list --porcelain` holds a block per worktree: the
/// `worktree <dir>` head then `branch refs/heads/<name>`. Reuse asks
/// for both — a dir checked out on another branch is not this area.
/// git prints the dir resolved, so the looked-for path resolves too
/// — a state dir reached through a symlink still matches; a dir
/// that does not exist yet cannot be listed.
pub fn worktree_listed(list: &str, dir: &Path, branch: &str) -> bool {
    match dir.canonicalize() {
        Ok(dir) => worktree_listed_path(list, &dir, branch),
        // A machine path cannot be canonicalized on the hub; compare the
        // machine's own spelling exactly, which `git worktree list` on
        // the machine already prints resolved.
        Err(_) => {
            let want = format!("worktree {}", dir.display());
            worktree_listed_exact(list, &want, branch)
        }
    }
}

/// [`worktree_listed`] where `dir` is already resolved (or, for a
/// machine path, the exact spelling the machine's git printed).
fn worktree_listed_path(list: &str, dir: &Path, branch: &str) -> bool {
    let want = format!("worktree {}", dir.display());
    let want_branch = format!("branch refs/heads/{branch}");
    let mut at = false;
    for line in list.lines() {
        if let Some(listed) = line.strip_prefix("worktree ") {
            at = line == want || Path::new(listed).canonicalize().ok().as_deref() == Some(dir);
        } else if at && line == want_branch {
            return true;
        }
    }
    false
}

/// [`worktree_listed`] comparing the exact `worktree <dir>` line — a
/// machine path's own spelling, never canonicalized on the hub (audit
/// §1.2).
fn worktree_listed_exact(list: &str, want: &str, branch: &str) -> bool {
    let want_branch = format!("branch refs/heads/{branch}");
    let mut at = false;
    for line in list.lines() {
        if line.starts_with("worktree ") {
            at = line == want;
        } else if at && line == want_branch {
            return true;
        }
    }
    false
}

/// A member repository's leaf name under `work/<area>/` — the
/// directory a workspace lays one worktree per distinct repository
/// into (D10).
fn member_leaf(member: &str) -> String {
    Path::new(member)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| member.to_string())
}

/// The repository a member path stands for — `rev-parse
/// --git-common-dir` through the injected runner, canonicalized when
/// possible: every linked worktree of one repository answers the same
/// directory. `--path-format=absolute` makes the main checkout answer
/// an absolute path like a linked worktree does, so canonicalizing
/// lands both on one spelling — a symlinked parent cannot split
/// them. A path git cannot answer keeps itself as its identity — the
/// probes below still report it. Mirrors `paths::common_dir`, which
/// shells out directly and cannot drive the fake seam.
fn member_common_dir(git: &mut GitRun<'_>, member: &str) -> PathBuf {
    let out = git(
        &[
            "-C",
            member,
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--end-of-options",
        ],
        member,
    );
    if out.code != 0 {
        return PathBuf::from(member);
    }
    let raw = PathBuf::from(out.stdout.trim());
    let abs = if raw.is_absolute() {
        raw
    } else {
        Path::new(member).join(raw)
    };
    abs.canonicalize().unwrap_or(abs)
}

/// One member per repository (D10): the identity is the member's
/// common dir, so a workspace that names one repository twice — a
/// checkout and its linked worktrees — lays its per-member worktree
/// once and can never collide on the one checkout a branch allows.
/// The main checkout (`.git` a directory, not a worktree's gitfile)
/// wins the slot, keeping the `work/<area>/<member-leaf>` names
/// sensible. Mirrors `paths::distinct` over the injected runner; a
/// member git cannot answer keeps itself as its identity and is
/// still probed below.
fn distinct_members<'a>(git: &mut GitRun<'_>, members: &'a [String]) -> Vec<&'a str> {
    let mut kept: Vec<(PathBuf, &'a str, bool)> = Vec::new();
    for member in members {
        let id = member_common_dir(git, member);
        let main = Path::new(member).join(".git").is_dir();
        match kept.iter_mut().find(|(mid, ..)| *mid == id) {
            None => kept.push((id, member.as_str(), main)),
            Some((_, stored, stored_main)) if main && !*stored_main => {
                *stored = member.as_str();
                *stored_main = main;
            }
            Some(_) => {}
        }
    }
    kept.into_iter().map(|(_, m, _)| m).collect()
}

/// Branch base resolution plan for an automated supervision audit task
/// (`audit_for = Some(target)`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuditBase {
    /// Target end commit for a single-repository studio.
    pub single: Option<String>,
    /// Per-member target end commit for a workspace studio, keyed by member
    /// leaf (`Some(sha)` for a parsed range, `None` for an unparseable range).
    /// Members absent from this map were untouched by the delivery and branch
    /// from integration normally.
    pub members: BTreeMap<String, Option<String>>,
    /// Fallback reasons already known from the ledger (missing delivery,
    /// empty/unparseable range, or unknown workspace member).
    pub unresolvable: Vec<String>,
}

/// Result of ensuring a role's work area.
#[derive(Debug, Clone, PartialEq)]
pub struct EnsureOutcome {
    /// Working directory path for the role.
    pub path: PathBuf,
    /// Fallback reasons encountered while branching an audit task (empty when
    /// all target commits resolved or an existing branch was reused).
    pub fallbacks: Vec<String>,
}

/// Parse a target delivery's recorded `commits` range into an [`AuditBase`],
/// reusing [`crate::checkwork::end_sha`].
///
/// In a single-repository studio (`members.is_empty()`), `commits` is a single
/// `A..B` range. In a workspace studio (`!members.is_empty()`), `commits` is a
/// comma-separated list of `<member>:A..B` parts as recorded by
/// [`crate::range::check_range_with`].
pub fn delivery_audit_base(commits: Option<&str>, members: &[String]) -> AuditBase {
    let mut base = AuditBase::default();
    let Some(raw) = commits else {
        base.unresolvable
            .push("target delivery record not found".into());
        return base;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        base.unresolvable.push("delivery records no commits".into());
        return base;
    }
    if members.is_empty() {
        match crate::checkwork::end_sha(trimmed) {
            Some(sha) => base.single = Some(sha.to_string()),
            None => base.unresolvable.push(format!(
                "could not parse delivery end commit from '{trimmed}'"
            )),
        }
        return base;
    }

    let known: BTreeSet<String> = members.iter().map(|m| member_leaf(m)).collect();
    let first = members.first().map(|m| member_leaf(m));
    parse_workspace_commits(trimmed, &known, first.as_deref(), &mut base);
    base
}

fn parse_workspace_commits(
    trimmed: &str,
    known: &BTreeSet<String>,
    first_member: Option<&str>,
    base: &mut AuditBase,
) {
    for raw_part in trimmed.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            base.unresolvable
                .push(format!("malformed workspace delivery range '{trimmed}'"));
            continue;
        }
        let (leaf, range) = match part.split_once(':') {
            Some((m, range)) if !range.contains(':') => (m.trim(), range),
            Some(_) => {
                base.unresolvable
                    .push(format!("malformed workspace delivery range part '{part}'"));
                continue;
            }
            None => {
                // Bare ranges are legacy single-repository deliveries; after
                // conversion the original repository is the first member.
                match first_member {
                    Some(first) => (first, part),
                    None => {
                        base.unresolvable
                            .push(format!("malformed workspace delivery range part '{part}'"));
                        continue;
                    }
                }
            }
        };
        if leaf.is_empty() {
            base.unresolvable
                .push(format!("malformed workspace delivery range part '{part}'"));
            continue;
        }
        if !known.contains(leaf) {
            base.unresolvable
                .push(format!("delivery member '{leaf}' is not in workspace"));
            continue;
        }
        match crate::checkwork::end_sha(range) {
            Some(sha) => {
                base.members.insert(leaf.to_string(), Some(sha.to_string()));
            }
            None => {
                base.members.insert(leaf.to_string(), None);
                base.unresolvable.push(format!(
                    "member '{leaf}': could not parse delivery end commit from '{range}'"
                ));
            }
        }
    }
}

/// Derive the [`AuditBase`] for `task_id` from `state` when the task is an
/// automated supervision audit (`audit_for = Some(target)`) in a git studio.
pub fn audit_base_for_task(state: &StudioState, task_id: &str) -> Option<AuditBase> {
    let task = state.tasks.get(task_id)?;
    let target = task.audit_for.as_ref()?;
    let cfg = state.studio.as_ref()?;
    if cfg.no_git {
        return None;
    }
    let commits = state
        .tasks
        .get(&target.task)
        .and_then(|bt| bt.deliveries.iter().find(|d| d.n == target.delivery))
        .map(|d| d.commits.as_str());
    Some(delivery_audit_base(commits, &cfg.members))
}

enum BranchBase<'a> {
    Head,
    Integration(&'a str),
    Audit {
        sha: Option<&'a str>,
        integration: &'a str,
        member_label: Option<&'a str>,
    },
}

fn resolve_start_point<'a>(
    git: &mut GitRun<'_>,
    repo: &str,
    base: BranchBase<'a>,
) -> (&'a str, Option<String>) {
    match base {
        BranchBase::Head => ("HEAD", None),
        BranchBase::Integration(integ) => (integ, None),
        BranchBase::Audit {
            sha: None,
            integration,
            ..
        } => (integration, None),
        BranchBase::Audit {
            sha: Some(sha),
            integration,
            member_label,
        } => {
            let spec = format!("{sha}^{{commit}}");
            let check = git(
                &[
                    "-C",
                    repo,
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "--end-of-options",
                    &spec,
                ],
                repo,
            );
            if check.code == 0 {
                return (sha, None);
            }
            let msg = match member_label {
                Some(m) => format!("member '{m}': could not resolve delivery commit '{sha}'"),
                None => format!("could not resolve delivery commit '{sha}'"),
            };
            (integration, Some(msg))
        }
    }
}

/// One worktree, creating its branch when needed. `path_name` is the
/// directory under `work/`; `branch_name` is the `backlot/<studio>/`
/// suffix — for a workspace member the two differ, since every member
/// shares one branch naming scheme. `base` chooses the branch point for
/// a new branch (never moved if the worktree or branch already exists).
fn ensure_worktree(
    git: &mut GitRun<'_>,
    studio: &str,
    repo: &str,
    dir: &Path,
    path_name: &str,
    branch_name: &str,
    base: BranchBase<'_>,
) -> Result<(PathBuf, bool, Option<String>), AreaFail> {
    let work = dir.join("work").join(path_name);
    let branch = format!("backlot/{studio}/{branch_name}");
    let list = git(&["-C", repo, "worktree", "list", "--porcelain"], repo);
    fail_on(&list)?;
    if worktree_listed(&list.stdout, &work, &branch) {
        return Ok((work, false, None));
    }
    let heads = format!("refs/heads/{branch}");
    let verify = git(
        &["-C", repo, "rev-parse", "--verify", "--quiet", &heads],
        repo,
    );
    let work_s = work.to_string_lossy().into_owned();
    let (add, fallback) = if verify.code == 0 {
        // The branch already exists — a recast or a pruned worktree:
        // attach it, work continues on top.
        (
            git(&["-C", repo, "worktree", "add", &work_s, &branch], repo),
            None,
        )
    } else {
        let (start_point, fallback) = resolve_start_point(git, repo, base);
        (
            git(
                &[
                    "-C",
                    repo,
                    "worktree",
                    "add",
                    "-b",
                    &branch,
                    &work_s,
                    start_point,
                ],
                repo,
            ),
            fallback,
        )
    };
    fail_on(&add)?;
    Ok((work, verify.code != 0, fallback))
}

/// Inputs to [`ensure_with_audit`].
pub struct EnsureSpec<'a> {
    pub studio: &'a str,
    pub repo: &'a str,
    pub members: &'a [String],
    pub no_git: bool,
    pub dir: &'a Path,
    pub area: &'a Area,
    pub audit_base: Option<&'a AuditBase>,
}

/// Test convenience wrapper for [`ensure_with_audit`] with `audit_base = None`.
#[cfg(test)]
pub fn ensure(
    git: &mut GitRun<'_>,
    studio: &str,
    repo: &str,
    members: &[String],
    no_git: bool,
    dir: &Path,
    area: &Area,
) -> Result<PathBuf, AreaFail> {
    ensure_with_audit(
        git,
        EnsureSpec {
            studio,
            repo,
            members,
            no_git,
            dir,
            area,
            audit_base: None,
        },
    )
    .map(|o| o.path)
}

/// Make sure the area exists and answer the cwd the terminal gets.
/// `Repo` needs nothing; the others first prove every repository in
/// play is a git work tree — `NotGit` starts no actor or director.
/// `members` is empty for a single-repository studio; a workspace
/// lays one worktree per distinct repository under
/// `work/<area>/<member-leaf>` and the role's cwd is the
/// `work/<area>` directory itself (D10). Members naming one
/// repository twice — a checkout and its linked worktrees — count
/// once, preferring the main checkout. A studio bound with no git
/// shares the bound path between every role. When `audit_base` is
/// supplied (`audit_for = Some(target)`), new branches start at the
/// target delivery's end commit (per member in a workspace), falling
/// back to integration if unresolvable.
pub fn ensure_with_audit(
    git: &mut GitRun<'_>,
    spec: EnsureSpec<'_>,
) -> Result<EnsureOutcome, AreaFail> {
    let EnsureSpec {
        studio,
        repo,
        members,
        no_git,
        dir,
        area,
        audit_base,
    } = spec;
    if matches!(area, Area::Repo) || no_git {
        return Ok(EnsureOutcome {
            path: PathBuf::from(repo),
            fallbacks: Vec::new(),
        });
    }
    let repos: Vec<&str> = match members.is_empty() {
        true => vec![repo],
        false => distinct_members(git, members),
    };
    for member in &repos {
        let probe = git(
            &["-C", member, "rev-parse", "--is-inside-work-tree"],
            member,
        );
        if probe.code != 0 || probe.stdout.trim() != "true" {
            return Err(AreaFail::NotGit);
        }
    }
    // Task areas branch off the integration tip, so it exists first —
    // even when the director has not started yet. Per member in a
    // workspace; the single-repository layout keeps `work/<name>`.
    let workspace = !members.is_empty();
    for member in &repos {
        let path = match workspace {
            true => format!("integration/{}", member_leaf(member)),
            false => "integration".to_string(),
        };
        ensure_worktree(
            git,
            studio,
            member,
            dir,
            &path,
            "integration",
            BranchBase::Head,
        )?;
    }
    match area {
        Area::Integration => Ok(EnsureOutcome {
            path: dir.join("work").join("integration"),
            fallbacks: Vec::new(),
        }),
        Area::Task(task) => {
            let integ = format!("backlot/{studio}/integration");
            let mut fallbacks = Vec::new();
            let mut created_any = false;
            for member in &repos {
                let leaf = member_leaf(member);
                let path = match workspace {
                    true => format!("{task}/{leaf}"),
                    false => task.clone(),
                };
                let base = match audit_base {
                    None => BranchBase::Integration(&integ),
                    Some(ab) if !workspace => BranchBase::Audit {
                        sha: ab.single.as_deref(),
                        integration: &integ,
                        member_label: None,
                    },
                    Some(ab) => match ab.members.get(&leaf) {
                        Some(maybe_sha) => BranchBase::Audit {
                            sha: maybe_sha.as_deref(),
                            integration: &integ,
                            member_label: Some(&leaf),
                        },
                        None => BranchBase::Integration(&integ),
                    },
                };
                let (_, created, fallback) =
                    ensure_worktree(git, studio, member, dir, &path, task, base)?;
                if created {
                    created_any = true;
                }
                if let Some(msg) = fallback {
                    fallbacks.push(msg);
                }
            }
            if created_any && let Some(ab) = audit_base {
                for msg in &ab.unresolvable {
                    if !fallbacks.contains(msg) {
                        fallbacks.push(msg.clone());
                    }
                }
            }
            Ok(EnsureOutcome {
                path: dir.join("work").join(task),
                fallbacks,
            })
        }
        Area::Repo => unreachable!(),
    }
}
