//! `backlot studio member add`: add one repository to a running
//! workspace studio, materialize only that member's work areas, and record
//! `studio.member_added` after the filesystem work succeeds.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::NewEvent;
use backlot_model::event::EventKind;
use backlot_model::state::StudioState;

use crate::cli::{Caller, Env, Fail};
use crate::member_add_ops::{AddedMemberSpec, materialize_added_member};
use crate::member_convert_ops::materialize_conversion;
use crate::member_convert_preflight::preflight as preflight_conversion;
use crate::store::{self, Pending};
use crate::verbs::require_studio_dir;
use backlot_model::members::{MemberSpec, NewRepoSpec};

fn leaf(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
}

fn started_tasks(state: &StudioState, sdir: &Path) -> Vec<String> {
    let mut out: Vec<String> = state
        .tasks
        .values()
        .filter(|t| {
            !t.status.is_terminal()
                && t.cast.is_some()
                && state
                    .roles
                    .contains_key(&format!("actor-{}-c{}", t.id, t.casts.len()))
                && sdir.join("work").join(&t.id).is_dir()
        })
        .map(|t| t.id.clone())
        .collect();
    out.sort();
    out
}

fn growth_calm(state: &StudioState) -> bool {
    state.tasks.values().all(|t| t.status.is_terminal())
        && state
            .roles
            .values()
            .all(|r| !r.live && !r.held && r.restart.is_none())
}

fn check_workspace_state(state: &StudioState) -> Result<(), Fail> {
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;
    if cfg.no_git {
        return Err(Fail::refused(
            "studio member add requires a git workspace; a no-git studio has no member repositories",
        ));
    }
    if cfg.machine.is_some() {
        return Err(Fail::refused(
            "studio member add is not available on --machine studios",
        ));
    }
    if state.finished.is_some() && !growth_calm(state) {
        return Err(Fail::refused(
            "studio member add on a finished studio requires every task terminal and no role live, held or restarting",
        ));
    }
    if !cfg.checks.is_empty() {
        return Err(Fail::refused(
            "[[checks]] need a single git repository — a workspace or no-git studio cannot run them",
        ));
    }
    Ok(())
}

fn canonical_member(member: &MemberSpec) -> Result<MemberSpec, Fail> {
    let mut one = crate::members::canonicalize_members(std::slice::from_ref(member))?;
    Ok(one.remove(0))
}

fn inside_state_dir(env: &Env, source: &str) -> bool {
    let root = env
        .get("BACKLOT_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| store::root_dir(&env.vars));
    let root = fs::canonicalize(&root).unwrap_or(root);
    let src = fs::canonicalize(source).unwrap_or_else(|_| PathBuf::from(source));
    src.starts_with(root)
}

fn check_member_collision(
    state: &StudioState,
    env: &Env,
    member: &MemberSpec,
    git: &mut crate::gitcmd::GitRun<'_>,
) -> Result<(), Fail> {
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;
    if cfg.members.iter().any(|m| leaf(m) == member.name) {
        return Err(Fail::refused(format!(
            "duplicate member name '{}'",
            member.name
        )));
    }
    if inside_state_dir(env, &member.path) {
        return Err(Fail::refused(format!(
            "member '{}' ({}): path is inside the backlot state directory",
            member.name, member.path
        )));
    }
    if !crate::members::is_git_repo_root(git, Path::new(&member.path))? {
        return Err(Fail::refused(format!(
            "member '{}' ({}): not a git repository",
            member.name, member.path
        )));
    }
    let new_common = crate::members::git_common_dir(git, Path::new(&member.path), &member.name)?;
    for existing in &cfg.members {
        let old = crate::members::git_common_dir(git, Path::new(existing), leaf(existing))?;
        if old == new_common {
            return Err(Fail::refused(format!(
                "member '{}' shares a git repository with existing member '{}'",
                member.name,
                leaf(existing)
            )));
        }
    }
    Ok(())
}

fn check_branch_collisions(
    git: &mut crate::gitcmd::GitRun<'_>,
    member: &MemberSpec,
    studio: &str,
    tasks: &[String],
) -> Result<(), Fail> {
    let mut branches = vec![format!("backlot/{studio}/integration")];
    branches.extend(tasks.iter().map(|t| format!("backlot/{studio}/{t}")));
    for branch in branches {
        let out = git(
            &[
                "-C",
                &member.path,
                "rev-parse",
                "--verify",
                &format!("refs/heads/{branch}"),
            ],
            &member.path,
        );
        if out.code == 0 {
            return Err(Fail::refused(format!(
                "member '{}' already has branch '{branch}'",
                member.name
            )));
        }
    }
    Ok(())
}

fn check_target_and_manifest(base: &Path, studio: &str, name: &str) -> Result<(), Fail> {
    let target = crate::members::workspace_dir(base, studio).join(name);
    if target.exists() {
        return Err(Fail::refused(format!(
            "workspace member target already exists: {}",
            target.display()
        )));
    }
    let sdir = store::studio_dir(base, studio);
    if let Some(manifest) = crate::members_ops::read_manifest(&sdir)?
        && (manifest.members.iter().any(|m| m.name == name)
            || manifest.new_repos.iter().any(|n| n == name))
    {
        return Err(Fail::refused(format!("duplicate member name '{name}'")));
    }
    Ok(())
}

fn check_new_repo_collision(state: &StudioState, name: &str) -> Result<(), Fail> {
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio recorded yet"))?;
    if cfg.members.iter().any(|m| leaf(m) == name) {
        return Err(Fail::refused(format!("duplicate member name '{name}'")));
    }
    Ok(())
}

/// Validate, materialize and record one member addition. `--dry-run`
/// performs every state/git validation that writes nothing and prints the
/// same member plan `studio new` uses.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    base: &Path,
    env: &Env,
    caller: &Caller,
    member: Option<MemberSpec>,
    new_repo: Option<NewRepoSpec>,
    repo_name: Option<String>,
    reason: String,
    dry_run: bool,
    json: bool,
) -> Result<String, Fail> {
    if caller.role != "user" {
        return Err(Fail::refused(format!(
            "role '{}' cannot do this; only the user can",
            caller.role
        )));
    }
    let dir = store::studio_dir(base, &caller.studio);
    require_studio_dir(&dir, &caller.studio)?;
    let state = store::load_state(&dir).map_err(crate::hwood::store_fail)?;
    let converting = state
        .studio
        .as_ref()
        .is_some_and(|cfg| cfg.members.is_empty());
    if !converting {
        if repo_name.is_some() {
            return Err(Fail::usage(
                "--repo-name is only for converting a single-repository studio",
            ));
        }
        check_workspace_state(&state)?;
    } else {
        crate::member_convert_preflight::state_gate(&state, &dir, &caller.studio)?;
    }
    let tasks = started_tasks(&state, &dir);
    let mut git = crate::gitcmd::real_git;

    let (spec, plan_members, plan_new_repos) = match (member, new_repo) {
        (Some(raw), None) => {
            let member = canonical_member(&raw)?;
            check_member_collision(&state, env, &member, &mut git)?;
            (
                AddedMemberSpec::Member(member.clone()),
                vec![member],
                Vec::new(),
            )
        }
        (None, Some(nr)) => {
            crate::members::validate_specs(&mut git, &[], std::slice::from_ref(&nr))?;
            check_new_repo_collision(&state, &nr.name)?;
            (AddedMemberSpec::NewRepo(nr.clone()), Vec::new(), vec![nr])
        }
        _ => return Err(Fail::usage("pick exactly one of --member or --new-repo")),
    };

    let spec_name = match &spec {
        AddedMemberSpec::Member(m) => m.name.as_str(),
        AddedMemberSpec::NewRepo(nr) => nr.name.as_str(),
    };
    check_target_and_manifest(base, &caller.studio, spec_name)?;
    let conversion = if converting {
        let pre = preflight_conversion(
            &state,
            &dir,
            &caller.studio,
            repo_name.as_deref(),
            spec_name,
            &mut git,
        )?;
        if let AddedMemberSpec::Member(m) = &spec {
            let old_common =
                crate::members::git_common_dir(&mut git, Path::new(&pre.source), &pre.old_name)?;
            let new_common = crate::members::git_common_dir(&mut git, Path::new(&m.path), &m.name)?;
            if old_common == new_common {
                return Err(Fail::refused(format!(
                    "member '{}' shares a git repository with the original member '{}'",
                    m.name, pre.old_name
                )));
            }
        }
        Some(pre)
    } else {
        None
    };
    if let AddedMemberSpec::Member(m) = &spec {
        check_branch_collisions(&mut git, m, &caller.studio, &tasks)?;
    }

    if dry_run {
        let plan = crate::members::inspect_plan(&mut git, &plan_members, &plan_new_repos)?;
        if json {
            let (name, source, new_repo_flag) = match &spec {
                AddedMemberSpec::Member(m) => (m.name.clone(), Some(m.path.clone()), false),
                AddedMemberSpec::NewRepo(nr) => (nr.name.clone(), None, true),
            };
            return serde_json::to_string_pretty(&serde_json::json!({
                "studio": caller.studio,
                "dry_run": true,
                "member": { "name": name, "source": source, "new_repo": new_repo_flag },
                "plan": plan,
                "tasks": tasks,
                "conversion": conversion.as_ref().map(|pre| serde_json::json!({
                    "workspace": crate::members::workspace_dir(base, &caller.studio),
                    "original_member": pre.old_name,
                    "source": pre.source,
                    "base_sha": pre.base_sha,
                    "terminal_tasks": pre.terminal_tasks,
                })),
            }))
            .map_err(|e| Fail::refused(e.to_string()));
        }
        let mut out = format!("dry run: studio member add {}\n", caller.studio);
        if let Some(pre) = &conversion {
            out.push_str(&format!(
                "  convert original repository {} as member {}\n",
                pre.source, pre.old_name
            ));
        }
        for line in plan {
            out.push_str(&format!("  {line}\n"));
        }
        out.push_str(&format!(
            "  work/integration plus {} started task(s)\n",
            tasks.len()
        ));
        return Ok(out.trim_end().to_string());
    }

    if let Some(pre) = conversion {
        let (facts, mut guard) =
            materialize_conversion(base, &caller.studio, &pre, &spec, &mut git)?;
        let push_remotes = crate::guard_git::probe_remotes(
            &facts.added.path,
            std::slice::from_ref(&facts.added.path),
            false,
        );
        let by = caller.by();
        let event_reason = reason.clone();
        let event_facts = facts.added.clone();
        let conversion_facts = facts.clone();
        let events = store::append_many(&dir, move |_, _| {
            Ok::<Vec<Pending>, Fail>(vec![
                Pending {
                    event: NewEvent::new(
                        by.clone(),
                        EventKind::StudioConverted {
                            workspace: conversion_facts.workspace,
                            name: conversion_facts.old_name,
                            path: conversion_facts.old_path,
                            source: conversion_facts.source,
                            base_sha: conversion_facts.base_sha,
                            reason: event_reason.clone(),
                            card: None,
                        },
                    ),
                    files: Vec::new(),
                },
                Pending {
                    event: NewEvent::new(
                        by,
                        EventKind::StudioMemberAdded {
                            name: event_facts.name,
                            path: event_facts.path,
                            source: event_facts.source,
                            git_ref: event_facts.git_ref,
                            base_sha: event_facts.base_sha,
                            new_repo: event_facts.new_repo,
                            push_remotes,
                            reason: event_reason,
                            card: None,
                        },
                    ),
                    files: Vec::new(),
                },
            ])
        })?;
        guard.commit();
        if json {
            return serde_json::to_string_pretty(&serde_json::json!({
                "studio": caller.studio,
                "dry_run": false,
                "seq": events[0].seq,
                "member_add_seq": events[1].seq,
                "conversion": {
                    "workspace": facts.workspace,
                    "original_member": facts.old_name,
                    "path": facts.old_path,
                    "source": facts.source,
                    "base_sha": facts.base_sha,
                },
                "member": {
                    "name": facts.added.name,
                    "path": facts.added.path,
                    "source": facts.added.source,
                    "git_ref": facts.added.git_ref,
                    "base_sha": facts.added.base_sha,
                    "new_repo": facts.added.new_repo,
                },
            }))
            .map_err(|e| Fail::refused(e.to_string()));
        }
        return Ok(format!(
            "event {}: studio.converted {}; event {}: studio.member_added {}",
            events[0].seq, facts.old_name, events[1].seq, facts.added.name
        ));
    }

    let (facts, mut guard) =
        materialize_added_member(base, &caller.studio, &spec, &tasks, &mut git)?;
    let push_remotes =
        crate::guard_git::probe_remotes(&facts.path, std::slice::from_ref(&facts.path), false);
    let event_facts = facts.clone();
    let by = caller.by();
    let event_reason = reason.clone();
    let event = store::append(&dir, move |_, _| {
        Ok::<Pending, Fail>(Pending {
            event: NewEvent::new(
                by,
                EventKind::StudioMemberAdded {
                    name: event_facts.name,
                    path: event_facts.path,
                    source: event_facts.source,
                    git_ref: event_facts.git_ref,
                    base_sha: event_facts.base_sha,
                    new_repo: event_facts.new_repo,
                    push_remotes,
                    reason: event_reason,
                    card: None,
                },
            ),
            files: Vec::new(),
        })
    })?;
    guard.commit();
    if json {
        return serde_json::to_string_pretty(&serde_json::json!({
            "studio": caller.studio,
            "dry_run": false,
            "seq": event.seq,
            "member": {
                "name": facts.name,
                "path": facts.path,
                "source": facts.source,
                "git_ref": facts.git_ref,
                "base_sha": facts.base_sha,
                "new_repo": facts.new_repo,
            },
            "tasks": tasks,
        }))
        .map_err(|e| Fail::refused(e.to_string()));
    }
    Ok(format!(
        "event {}: studio.member_added {}",
        event.seq, facts.name
    ))
}
