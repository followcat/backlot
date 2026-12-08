//! Studio lifecycle handlers for `plugin.backlot.req` (B1b): `studio
//! new|finish|prune|delete|restore` and the New Studio dialog's
//! `repos` / `runners` probes, each run by the same code the local CLI
//! uses.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use backlot_model::event::StudioMode;
use backlot_model::req_results::{
    StudioFinishResult, StudioHoldResult, StudioKindResult, StudioNewResult, StudioParkResult,
    StudioPlan, StudioReopenResult, StudioUnholdResult,
};
use backlot_model::req_wire::ReqAction;
use serde_json::Value;

use crate::args::{Cmd, TextSource};
use crate::cli::{Caller, Env, Fail, check_studio_name};
use crate::daemon::Stage;
use crate::{commands, confirm, delete, draft, prune, repos, restore, store};

/// Whether this action belongs to the studio lifecycle half of the
/// dispatcher.
pub(crate) fn handles(action: &ReqAction) -> bool {
    matches!(
        action,
        ReqAction::StudioNew { .. }
            | ReqAction::StudioKindSet { .. }
            | ReqAction::StudioFinish { .. }
            | ReqAction::StudioReopen { .. }
            | ReqAction::StudioHold { .. }
            | ReqAction::StudioUnhold { .. }
            | ReqAction::StudioPark { .. }
            | ReqAction::StudioUnpark { .. }
            | ReqAction::StudioPrune { .. }
            | ReqAction::StudioDelete { .. }
            | ReqAction::StudioRestore { .. }
            | ReqAction::Repos { .. }
            | ReqAction::Runners
            | ReqAction::Version
            | ReqAction::SkillInstall { .. }
            | ReqAction::SkillUninstall { .. }
    )
}

/// Run one studio-lifecycle request on the server's base.
pub(crate) async fn dispatch(
    stage: &Stage,
    env: &Env,
    action: ReqAction,
    token: Option<String>,
) -> Result<Value, Fail> {
    match action {
        ReqAction::StudioNew {
            id,
            title,
            repo,
            cast,
            mode,
            studio_kind,
            init,
            no_git,
            members,
            new_repos,
            ask,
            dry_run,
        } => studio_new(
            &stage.base,
            env,
            id,
            title,
            repo,
            cast,
            mode,
            studio_kind,
            init,
            no_git,
            members,
            new_repos,
            ask,
            dry_run,
        ),
        ReqAction::StudioKindSet {
            studio,
            studio_kind: kind,
            reason,
            as_role,
        } => studio_kind(&stage.base, env, studio, kind, reason, as_role),
        ReqAction::StudioFinish {
            studio,
            reason,
            force,
        } => studio_finish(&stage.base, env, studio, reason, force),
        ReqAction::StudioReopen { studio, reason } => {
            studio_reopen(&stage.base, env, studio, reason)
        }
        ReqAction::StudioHold {
            studio,
            reason,
            as_role,
        } => studio_hold(&stage.base, env, studio, reason, as_role),
        ReqAction::StudioUnhold { studio, as_role } => {
            studio_unhold(&stage.base, env, studio, as_role)
        }
        ReqAction::StudioPark {
            studio,
            reason,
            as_role,
        } => studio_park(
            &stage.base,
            env,
            studio,
            as_role,
            Cmd::StudioPark { reason },
            "studio.parked",
        ),
        ReqAction::StudioUnpark {
            studio,
            reason,
            as_role,
        } => studio_park(
            &stage.base,
            env,
            studio,
            as_role,
            Cmd::StudioUnpark { reason },
            "studio.unparked",
        ),
        ReqAction::StudioPrune {
            studio,
            all_finished,
            dry_run,
            force,
        } => prune_cmd(stage, studio, all_finished, dry_run, force, token),
        ReqAction::StudioDelete {
            studio,
            dry_run,
            force,
        } => delete_cmd(stage, studio, dry_run, force, token).await,
        ReqAction::StudioRestore {
            archived,
            name,
            dry_run,
        } => restore_cmd(&stage.base, archived, name, dry_run, token),
        ReqAction::Repos { from, all } => {
            to_json(repos::scan(env, Some(&stage.base), from.as_deref(), all)?)
        }
        ReqAction::Runners => to_json(crate::runners::detect_report::rows(env)),
        ReqAction::Version => to_json(format!("backlot {}", env!("CARGO_PKG_VERSION"))),
        ReqAction::SkillInstall {
            agents,
            force,
            as_role,
        } => {
            if as_role.as_deref().is_some_and(|role| role != "user") {
                return Err(Fail::refused("agent skill requests are person-only"));
            }
            let output = crate::skill::install(&agents, false, force, env)?;
            stage.refresh_skill_state();
            crate::stagelog::stage_log!("skill.install requested by the person");
            let env = Env {
                vars: stage.env_vars.clone(),
            };
            to_json(backlot_model::req_results::SkillResult {
                action: "install".into(),
                output,
                skill: crate::skill_status::report(&env),
            })
        }
        ReqAction::SkillUninstall { agents, as_role } => {
            if as_role.as_deref().is_some_and(|role| role != "user") {
                return Err(Fail::refused("agent skill requests are person-only"));
            }
            let output = crate::skill::uninstall_agents(&agents, env)?;
            stage.refresh_skill_state();
            crate::stagelog::stage_log!("skill.uninstall requested by the person");
            let env = Env {
                vars: stage.env_vars.clone(),
            };
            to_json(backlot_model::req_results::SkillResult {
                action: "uninstall".into(),
                output,
                skill: crate::skill_status::report(&env),
            })
        }
        _ => unreachable!("handles() gates the studio actions"),
    }
}

#[allow(clippy::too_many_arguments)]
fn studio_new(
    base: &Path,
    env: &Env,
    id: String,
    title: String,
    repo: String,
    cast: String,
    mode: Option<StudioMode>,
    studio_kind: Option<backlot_model::event::StudioKind>,
    init: bool,
    no_git: bool,
    members: Vec<backlot_model::members::MemberSpec>,
    new_repos: Vec<backlot_model::members::NewRepoSpec>,
    ask: Option<String>,
    dry_run: bool,
) -> Result<Value, Fail> {
    let id = check_studio_name(&id)?;
    let has_members = !members.is_empty() || !new_repos.is_empty();
    let repo = if has_members {
        for m in &members {
            crate::args_studio::check_repo_absolute(&m.path)?;
        }
        crate::members::workspace_dir(base, &id)
            .to_string_lossy()
            .into_owned()
    } else {
        crate::args_studio::check_repo_absolute(&repo)?;
        crate::args_studio::canonical_repo(&repo)
    };
    let ask = match ask {
        Some(body) if body.trim().is_empty() => return Err(Fail::refused("the ask is empty")),
        other => other,
    };
    let cast_file = TempFile::new("cast", &cast)?;
    if dry_run {
        let members_plan = if has_members {
            let canon = crate::members::canonicalize_members(&members)?;
            draft::check_plan(base, &id, &canon, &new_repos, cast_file.path(), env)?
        } else {
            draft::check(base, &id, &repo, cast_file.path(), env, init, no_git)?;
            Vec::new()
        };
        let notes = draft::dry_run_notes(cast_file.path())?;
        return to_json(StudioNewResult {
            studio: id,
            title,
            repo,
            dry_run: true,
            members_plan,
            seq: None,
            ask_seq: None,
            first_message: ask.as_deref().map(crate::studio_fmt::first_message_line),
            notes,
        });
    }
    let ask_file = match &ask {
        Some(body) => Some(TempFile::new("ask", body)?),
        None => None,
    };
    let caller = Caller::doc_user(&id);
    let cmd = Cmd::StudioNew {
        title: Some(title.clone()),
        repo: if has_members {
            None
        } else {
            Some(repo.clone())
        },
        cast_file: Some(cast_file.path().to_path_buf()),
        dry_run: false,
        interactive: false,
        mode,
        kind: studio_kind,
        init,
        no_git,
        members,
        new_repos,
        ask: ask_file
            .as_ref()
            .map(|f| TextSource::File(f.path().to_path_buf())),
        // A remote `studio new` never names a machine: its `--repo`
        // resolves on the hub, and machine placement travels with the
        // person's own local `--machine` (B4 slice 2).
        machine: None,
        install: false,
    };
    let (built, mut guard) = commands::build_studio_new(&caller, cmd, env, base)?;
    let dir = store::studio_dir(base, &id);
    let event = store::append(&dir, built)?;
    if let Some(g) = guard.as_mut() {
        g.commit();
    }
    let ask_seq = match ask_file {
        Some(file) => {
            let queued = commands::ask_cmd(caller.by(), file.path().to_path_buf())?;
            Some(store::append(&dir, queued)?.seq)
        }
        None => None,
    };
    to_json(StudioNewResult {
        studio: id,
        title,
        repo,
        dry_run: false,
        members_plan: Vec::new(),
        seq: Some(event.seq),
        ask_seq,
        first_message: None,
        notes: Vec::new(),
    })
}

/// `studio kind --kind <k> --reason <r>` over the queue: the caller the
/// CLI declared in `as_role` (the person or the producer) records the
/// `studio.kind` event. The local CLI
/// resolves the same caller from `--as`/`BACKLOT_ROLE`, and the model's
/// append gate and validators apply the identical role and reason rules
/// here, so the server refuses exactly what the host would.
fn studio_kind(
    base: &Path,
    env: &Env,
    studio: String,
    studio_kind: backlot_model::event::StudioKind,
    reason: String,
    as_role: Option<String>,
) -> Result<Value, Fail> {
    let id = check_studio_name(&studio)?;
    let role = as_role.unwrap_or_else(|| "user".into());
    let mut caller = Caller::doc_user(&id);
    caller.role = role;
    let built = commands::build(
        &caller,
        Cmd::StudioKind {
            kind: studio_kind,
            reason,
        },
        env,
        base,
    )?;
    let event = store::append(&store::studio_dir(base, &id), built)?;
    to_json(StudioKindResult {
        studio: id,
        seq: event.seq,
        kind: studio_kind,
    })
}

fn studio_finish(
    base: &Path,
    _env: &Env,
    studio: String,
    reason: String,
    force: bool,
) -> Result<Value, Fail> {
    let id = check_studio_name(&studio)?;
    let caller = Caller::doc_user(&id);
    // The finish writes its scorecard beside the ledger; a compute
    // error is logged and never fails the finish.
    let (event, _) = commands::finish_studio(base, &id, caller.by(), reason.clone(), force)?;
    to_json(StudioFinishResult {
        studio: id,
        seq: event.seq,
        reason,
    })
}

fn studio_reopen(base: &Path, env: &Env, studio: String, reason: String) -> Result<Value, Fail> {
    let id = check_studio_name(&studio)?;
    let caller = Caller::doc_user(&id);
    let built = commands::build(
        &caller,
        Cmd::StudioReopen {
            reason: reason.clone(),
        },
        env,
        base,
    )?;
    let event = store::append(&store::studio_dir(base, &id), built)?;
    to_json(StudioReopenResult {
        studio: id,
        seq: event.seq,
        reason,
    })
}

fn studio_hold(
    base: &Path,
    env: &Env,
    studio: String,
    reason: Option<String>,
    as_role: Option<String>,
) -> Result<Value, Fail> {
    let id = check_studio_name(&studio)?;
    let role = as_role.unwrap_or_else(|| "user".into());
    let mut caller = Caller::doc_user(&id);
    caller.role = role;
    let built = commands::build(
        &caller,
        Cmd::StudioHold {
            reason: reason.clone(),
        },
        env,
        base,
    )?;
    let event = store::append(&store::studio_dir(base, &id), built)?;
    to_json(StudioHoldResult {
        studio: id,
        seq: event.seq,
        reason,
    })
}

fn studio_unhold(
    base: &Path,
    env: &Env,
    studio: String,
    as_role: Option<String>,
) -> Result<Value, Fail> {
    let id = check_studio_name(&studio)?;
    let role = as_role.unwrap_or_else(|| "user".into());
    let mut caller = Caller::doc_user(&id);
    caller.role = role;
    let built = commands::build(&caller, Cmd::StudioUnhold, env, base)?;
    let event = store::append(&store::studio_dir(base, &id), built)?;
    to_json(StudioUnholdResult {
        studio: id,
        seq: event.seq,
    })
}

/// `studio park` / `studio unpark` through the server: the same command
/// build (and its user-or-Hollywood rule) the local CLI runs.
fn studio_park(
    base: &Path,
    env: &Env,
    studio: String,
    as_role: Option<String>,
    cmd: Cmd,
    event: &str,
) -> Result<Value, Fail> {
    let id = check_studio_name(&studio)?;
    let mut caller = Caller::doc_user(&id);
    caller.role = as_role.unwrap_or_else(|| "user".into());
    let built = commands::build(&caller, cmd, env, base)?;
    let appended = store::append(&store::studio_dir(base, &id), built)?;
    to_json(StudioParkResult {
        studio: id,
        seq: appended.seq,
        event: event.into(),
    })
}

fn prune_cmd(
    stage: &Stage,
    studio: Option<String>,
    all_finished: bool,
    dry_run: bool,
    force: bool,
    token: Option<String>,
) -> Result<Value, Fail> {
    let base = &stage.base;
    let client = Some(&stage.client);
    let studio = resolve_prune_studio(studio, all_finished)?;
    if dry_run {
        let report = prune::report_dyn(base, studio, all_finished, true, force, client)?;
        return to_json(StudioPlan {
            confirm_token: confirm::token(&report)?,
            report,
        });
    }
    let fresh = prune::report_dyn(base, studio.clone(), all_finished, true, force, client)?;
    confirm::verify(&fresh, token.as_deref())?;
    to_json(prune::report_dyn(
        base,
        studio,
        all_finished,
        false,
        force,
        client,
    )?)
}

fn resolve_prune_studio(
    studio: Option<String>,
    all_finished: bool,
) -> Result<Option<String>, Fail> {
    match studio {
        Some(name) => Ok(Some(check_studio_name(&name)?)),
        None if all_finished => Ok(None),
        None => Err(Fail::usage("missing studio (or --all-finished)")),
    }
}

async fn delete_cmd(
    stage: &Stage,
    studio: Option<String>,
    dry_run: bool,
    force: bool,
    token: Option<String>,
) -> Result<Value, Fail> {
    let studio =
        studio.ok_or_else(|| Fail::usage("missing studio: set BACKLOT_STUDIO or pass --studio"))?;
    let id = check_studio_name(&studio)?;
    let by = Caller::doc_user(&id).by();
    let client = Some(&stage.client);
    if dry_run {
        let report = delete::execute(&stage.base, &id, by, client, true, force).await?;
        return to_json(StudioPlan {
            confirm_token: confirm::token(&report)?,
            report,
        });
    }
    let fresh = delete::execute(&stage.base, &id, by.clone(), client, true, force).await?;
    confirm::verify(&fresh, token.as_deref())?;
    to_json(delete::execute(&stage.base, &id, by, client, false, force).await?)
}

fn restore_cmd(
    base: &Path,
    archived: String,
    name: Option<String>,
    dry_run: bool,
    token: Option<String>,
) -> Result<Value, Fail> {
    if dry_run {
        let report = restore::execute(base, &archived, name.as_deref(), true)?;
        return to_json(StudioPlan {
            confirm_token: confirm::token(&report)?,
            report,
        });
    }
    let fresh = restore::execute(base, &archived, name.as_deref(), true)?;
    if fresh.needs_confirm() {
        confirm::verify(&fresh, token.as_deref())?;
    }
    to_json(restore::execute(base, &archived, name.as_deref(), false)?)
}

fn to_json<T: serde::Serialize>(val: T) -> Result<Value, Fail> {
    serde_json::to_value(val).map_err(|e| Fail::refused(format!("result serialize: {e}")))
}

/// A request's content staged on the hub so the unchanged local code
/// can read it as a file; removed when the handler returns.
pub(crate) struct TempFile(PathBuf);

impl TempFile {
    fn new(kind: &str, body: &str) -> Result<Self, Fail> {
        stage_content(kind, body)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

/// Write request content (a cast file, an ask, a brief) to a temp file
/// under the system temp dir, removed on drop — the hub never resolves a
/// client path, so content is what travels. Shared with the person half
/// of the dispatcher (`studio cast set`).
pub(crate) fn stage_content(kind: &str, body: &str) -> Result<TempFile, Fail> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "backlot-req-{kind}-{}-{}.txt",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, body)
        .map_err(|e| Fail::refused(format!("cannot stage the {kind}: {e}")))?;
    Ok(TempFile(path))
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A carried body written under a chosen leaf in a fresh private temp
/// directory, so `commands::copy_to` records the same leaf the local verb
/// records. The whole directory is removed on drop.
pub(crate) struct NamedBody {
    dir: PathBuf,
    path: PathBuf,
}

impl NamedBody {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for NamedBody {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static NAMED_NEXT: AtomicU64 = AtomicU64::new(0);

fn named_seq() -> u64 {
    NAMED_NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Stage a carried body under `name` in a fresh mode-0700 temp directory, so
/// the verb's builder copies it under that exact leaf. `name` is the source
/// file's basename (already checked with `valid_body_name` on the role side);
/// `None` stages it under the local `--text`/`--stdin` name. A name with a
/// directory part, `..` or a control character — a hand-built request — is
/// refused before anything is written.
pub(crate) fn stage_named(kind: &str, body: &str, name: Option<&str>) -> Result<NamedBody, Fail> {
    let leaf = match name {
        Some(n) => {
            if !backlot_model::role_wire::valid_body_name(n) {
                return Err(Fail::refused(format!(
                    "refused a body name '{n}': no folder, no '..', no control characters, at most {} characters",
                    backlot_model::role_wire::MAX_BODY_NAME_CHARS
                )));
            }
            n.to_string()
        }
        // No source name (`--text`/`--stdin`): the local CLI stages these to
        // `backlot-body-<pid>-<n>.txt` before the builder copies them.
        None => format!("backlot-body-{}-{}.txt", std::process::id(), named_seq()),
    };
    let dir = claim_dir(kind)?;
    let path = dir.join(&leaf);
    std::fs::write(&path, body)
        .map_err(|e| Fail::refused(format!("cannot stage the {kind}: {e}")))?;
    Ok(NamedBody { dir, path })
}

/// Claim a fresh mode-0700 directory under the system temp dir, retrying on a
/// planted name.
fn claim_dir(kind: &str) -> Result<PathBuf, Fail> {
    for _ in 0..8 {
        let dir = std::env::temp_dir().join(format!(
            "backlot-req-{kind}-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            named_seq(),
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Fail::refused(format!("cannot stage the {kind}: {e}"))),
        }
    }
    Err(Fail::refused(format!(
        "cannot stage the {kind}: no free temporary directory"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_body_lands_under_its_own_leaf() {
        let staged = stage_named("plan", "the plan\n", Some("acme-v2-plan.md")).unwrap();
        assert_eq!(
            staged.path().file_name().unwrap().to_str().unwrap(),
            "acme-v2-plan.md"
        );
        assert_eq!(
            std::fs::read_to_string(staged.path()).unwrap(),
            "the plan\n"
        );
    }

    #[test]
    fn a_no_name_body_lands_under_the_local_staged_name() {
        let staged = stage_named("message", "hi\n", None).unwrap();
        let leaf = staged.path().file_name().unwrap().to_str().unwrap();
        assert!(
            leaf.starts_with("backlot-body-") && leaf.ends_with(".txt"),
            "{leaf}"
        );
    }

    #[test]
    fn a_crafted_name_is_refused_before_anything_is_written() {
        for bad in ["../x", "a/b", "..", ".hidden", "nul\u{0}"] {
            match stage_named("plan", "evil", Some(bad)) {
                Err(e) => assert!(e.message().contains("refused a body name"), "{bad:?}"),
                Ok(_) => panic!("{bad:?} should be refused"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_staged_directory_is_private_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let path = {
            let staged = stage_named("plan", "x", Some("f.md")).unwrap();
            let p = staged.path().to_path_buf();
            assert!(p.is_file());
            let dir = p.parent().unwrap();
            let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "the staging dir is private");
            p
        };
        assert!(!path.exists(), "the staging dir is removed on drop");
    }
}
