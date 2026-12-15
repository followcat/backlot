//! The command dispatch `cli::run` drives (split out under the file
//! size guideline): parse → identity → the no-ledger arms → the
//! reads → G2's `--text`/`--stdin` materialization → `exec_event`.

use crate::args::{Cmd, parse};
use crate::cli::{Env, Fail, base, check_identity, check_stage_caller, exec_event};
use crate::proc_guard::ProcessAncestry;

/// `run` with stdin already read — the tests' seam: `None` reads the
/// real stream, and only when a `--stdin` command asks for it (G2).
pub(crate) fn run_stdin(args: &[String], env: &Env, stdin: Option<&str>) -> Result<String, Fail> {
    let ancestry = ProcessAncestry::real();
    run_stdin_with_ancestry(args, env, stdin, &ancestry)
}

/// `run_stdin` with an explicit process-ancestry reader. Production callers
/// use [`run_stdin`]; CLI tests inject the person or role chain they exercise.
pub(crate) fn run_stdin_with_ancestry(
    args: &[String],
    env: &Env,
    stdin: Option<&str>,
    ancestry: &ProcessAncestry,
) -> Result<String, Fail> {
    let local_host = crate::server_cfg::system_hostname();
    let user = crate::server_cfg::env_user(&env.vars);
    run_stdin_with_host_ancestry(
        args,
        env,
        stdin,
        local_host.as_deref(),
        user.as_deref(),
        ancestry,
    )
}

#[cfg(test)]
pub(crate) fn run_stdin_with_host(
    args: &[String],
    env: &Env,
    stdin: Option<&str>,
    local_hostname: Option<&str>,
    current_user: Option<&str>,
) -> Result<String, Fail> {
    let ancestry = ProcessAncestry::real();
    run_stdin_with_host_ancestry(args, env, stdin, local_hostname, current_user, &ancestry)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_stdin_with_host_ancestry(
    args: &[String],
    env: &Env,
    stdin: Option<&str>,
    local_hostname: Option<&str>,
    current_user: Option<&str>,
    ancestry: &ProcessAncestry,
) -> Result<String, Fail> {
    let (mut common, mut cmd) = parse(args)?;
    if let Cmd::Help(u) = cmd {
        return Ok(format!("{u}\n{}", crate::args::COMMON));
    }
    if let Some(res) = crate::remote_read::route(args, &common, &cmd, env) {
        return res;
    }
    check_identity(&common, env)?;
    check_cli_gates(&cmd, &common, env, ancestry)?;
    // `-` and `--stdin` are one stream: stage them before the server
    // route, the reads, the wizard or the write can ask for them again.
    let _staged = crate::stdin_stage::materialize(&mut cmd, stdin)?;
    if matches!(
        cmd,
        Cmd::RepoNote(
            crate::args::RepoNoteCmd::Show { .. } | crate::args::RepoNoteCmd::Remove { .. }
        )
    ) {
        return crate::repo_note::admin(
            &common,
            match cmd {
                Cmd::RepoNote(rcmd) => rcmd,
                _ => unreachable!(),
            },
            env,
        );
    }
    if let Some(res) = crate::remote_doc_cli::route(
        &mut common,
        &cmd,
        env,
        stdin,
        local_hostname,
        current_user,
        ancestry,
    ) {
        return res;
    }
    if matches!(cmd, Cmd::StudioNew { .. }) && common.remote.is_some() {
        return Err(Fail::refused(
            "remote studio placement is Phase 2; create studios on the server host",
        ));
    }
    if matches!(cmd, Cmd::StudioMemberAdd { .. })
        && (common.remote.is_some() || common.server.is_some())
    {
        return Err(Fail::refused(
            "studio member add does not run over --server/--remote yet; run it on the studio host",
        ));
    }
    if let Cmd::StudioNew {
        interactive: true,
        title,
        repo,
        cast_file,
        dry_run,
        mode,
        kind,
        machine,
        install,
        ..
    } = &cmd
    {
        // The wizard resolves the answers itself, then runs the
        // ordinary `studio new` write — `exec_event` never sees
        // `interactive`.
        return crate::wizard::run(
            common,
            crate::wizard::WizardArgs {
                title: title.clone(),
                repo: repo.clone(),
                cast_file: cast_file.clone(),
                dry_run: *dry_run,
                mode: *mode,
                kind: *kind,
                machine: machine.clone(),
                install: *install,
            },
            env,
        );
    }
    if let Cmd::Approve {
        ref person,
        decision,
        scope,
        max_uses,
        retry_after_fix,
        evidence_run,
    } = cmd
    {
        if scope != crate::args::ApprovalScope::Once
            && person != backlot_model::hollywood::HOLLYWOOD
        {
            let base = base(env, &common)?;
            let resolved = crate::cli::resolve_base(
                env,
                &common,
                &base,
                &crate::cli::studio_name(&common, env)?,
            )?;
            let opts = crate::permit_cmd::PermitOptions {
                max_uses,
                retry_after_fix,
                evidence_run,
            };
            return crate::permit_cmd::approve_scoped_with_ancestry(
                &common, env, &resolved, person, decision, scope, opts, ancestry,
            );
        }

        ancestry.check_cli_gate(crate::proc_guard::CliVerb::Approve { person }, &common, env)?;
        if person == backlot_model::hollywood::HOLLYWOOD {
            return crate::hwood::approve_with_ancestry(&common, env, decision, scope, ancestry);
        }
    }
    // `restart --person hollywood` restarts the overseer's own
    // terminal: its own ledger, carried out by the stage's `hplan`.
    if let Cmd::Restart {
        ref person,
        fresh,
        ref reason,
    } = cmd
        && person == backlot_model::hollywood::HOLLYWOOD
    {
        return crate::hwood::restart(&common, env, fresh, reason);
    }
    if let Cmd::Permit(ref pc) = cmd {
        let base = base(env, &common)?;
        let studio = crate::cli::studio_name(&common, env)?;
        let resolved = crate::cli::resolve_base(env, &common, &base, &studio)?;
        return crate::permit_cmd::permit_with_ancestry(&common, env, &resolved, pc, ancestry);
    }
    if let Cmd::Artifact(ref ac) = cmd {
        let base = base(env, &common)?;
        let studio = crate::cli::studio_name(&common, env)?;
        let resolved = crate::cli::resolve_base(env, &common, &base, &studio)?;
        return crate::artifact::run(&common, env, &resolved, ac);
    }
    if let Cmd::Evidence(ref ec) = cmd {
        let base = base(env, &common)?;
        let studio = crate::cli::studio_name(&common, env)?;
        let resolved = crate::cli::resolve_base(env, &common, &base, &studio)?;
        return crate::evidence::run(&common, env, &resolved, ec);
    }
    match cmd {
        // The stage connects itself; no ledger command needs it here.
        Cmd::StageStart => {
            check_stage_caller(&common, env)?;
            return crate::stage::start(&common, env);
        }
        Cmd::StageRun => {
            check_stage_caller(&common, env)?;
            return crate::stage::run(&common, env);
        }
        Cmd::StageStop => {
            check_stage_caller(&common, env)?;
            return crate::stage::stop(&common, env);
        }
        Cmd::StageWatch {
            ref target,
            restart,
        } => {
            check_stage_caller(&common, env)?;
            return crate::watchdog::watch(&common, env, target.clone(), restart);
        }
        Cmd::StageService { write } => {
            check_stage_caller(&common, env)?;
            return crate::service::run(&common, env, write);
        }
        Cmd::MachineInstall { ref machine } => {
            ancestry.check_cli_gate(crate::proc_guard::CliVerb::MachineInstall, &common, env)?;
            return crate::machine_backlot::run_cli_install(&common, env, machine);
        }
        Cmd::Server(scmd) => {
            ancestry.check_cli_gate(crate::proc_guard::CliVerb::ServerControl, &common, env)?;
            check_stage_caller(&common, env)?;
            return match scmd {
                crate::args::ServerCmd::Run => crate::server_mode::run(&common, env),
                crate::args::ServerCmd::Start => crate::server_mode::start(&common, env),
                crate::args::ServerCmd::Stop => crate::server_mode::stop(&common, env),
                crate::args::ServerCmd::Adopt {
                    dry_run,
                    stop_stages,
                    core,
                } => crate::server_adopt::run(&common, env, dry_run, stop_stages, core.as_deref()),
                crate::args::ServerCmd::Service { write } => {
                    crate::server_service::run(&common, env, write)
                }
            };
        }
        // Hollywood's own ledger needs no studio at all (D13).
        Cmd::Hollywood(..) | Cmd::Card(..) | Cmd::TellHollywood { .. } => {
            return crate::hwood::run_with_ancestry(common, cmd, env, ancestry);
        }
        Cmd::HouseRule(hcmd) => {
            if matches!(
                hcmd,
                crate::args::HouseRuleCmd::Disable { .. }
                    | crate::args::HouseRuleCmd::Enable { .. }
                    | crate::args::HouseRuleCmd::Remove { .. }
            ) {
                ancestry.check_cli_gate(
                    crate::proc_guard::CliVerb::HouseRuleAdmin,
                    &common,
                    env,
                )?;
            }
            return crate::house_rule::cli(&common, hcmd, env);
        }
        Cmd::PermsRevoke { .. } => {
            ancestry.check_cli_gate(crate::proc_guard::CliVerb::PermsRevoke, &common, env)?;
            return Err(Fail::refused("perms revoke is not implemented in Phase 1"));
        }
        // `runners` is local detection only — no core, no ledger.
        Cmd::Runners { json } => {
            return match json {
                true => crate::runners::detect::report_json(env),
                false => crate::runners::detect::report(env),
            };
        }
        // `guide` prints backlot's own docs, compiled into the binary
        // — no studio, no ledger, no disk search.
        Cmd::Guide {
            ref topic,
            ref grep,
            full,
        } => {
            return crate::guide::run_with(topic.as_deref(), grep.as_deref(), full);
        }
        // `skill` writes the agent skill file in the person's home —
        // local files only, no core, no ledger.
        Cmd::Skill(scmd) => {
            return crate::skill::run(scmd, env);
        }
        // `repos` reads the directory itself; `in_use_studio` needs
        // the ledger base, which `repos::run` resolves best-effort.
        Cmd::Repos {
            json,
            ref from,
            all,
        } => {
            return crate::repos::run(env, &common, json, from.as_deref(), all);
        }
        // `studio prune` reads the ledgers and reaps finished work —
        // no studio event is appended.
        Cmd::StudioPrune {
            studio,
            all_finished,
            dry_run,
            force,
            json,
        } => {
            ancestry.check_user_only("pruning a studio is the user's call", &common, env)?;
            // A positional studio wins; otherwise the pinned
            // `BACKLOT_STUDIO`/`--studio` names it. `--all-finished`
            // deliberately ignores a pinned studio.
            let named = match studio {
                Some(name) => Some(name),
                None if all_finished => None,
                None => Some(crate::cli::studio_name(&common, env)?),
            };
            let base = base(env, &common)?;
            let base = match &named {
                Some(name) => crate::cli::resolve_base(
                    env,
                    &common,
                    &base,
                    &crate::cli::check_studio_name(name)?,
                )?,
                None => base,
            };
            return crate::prune::run_checked(
                &common,
                env,
                ancestry,
                &base,
                named,
                all_finished,
                dry_run,
                force,
                json,
            );
        }
        // `studio delete` closes terminals, prunes worktrees/branches,
        // records `studio.deleted` and archives the ledger.
        Cmd::StudioDelete {
            studio,
            dry_run,
            force,
            json,
        } => {
            return crate::delete::run(env, &common, studio, dry_run, force, json);
        }
        // `studio migrate` rewrites logs at the current schema
        // version — under the same locks, no event appended.
        Cmd::StudioMigrate {
            studio,
            all,
            dry_run,
        } => {
            check_stage_caller(&common, env)?;
            let named = match studio {
                Some(name) => Some(name),
                None if all => None,
                None => Some(crate::cli::studio_name(&common, env)?),
            };
            let base = base(env, &common)?;
            let base = match &named {
                Some(name) => crate::cli::resolve_base(
                    env,
                    &common,
                    &base,
                    &crate::cli::check_studio_name(name)?,
                )?,
                None => base,
            };
            return crate::migrate::run(&base, named, all, dry_run);
        }
        // `studio list` reads every core directory (or the pinned
        // one) — no studio name, no event appended. `--archived`
        // reads the ledgers under `archive/` instead.
        Cmd::StudioList { json, archived } => {
            return crate::studio_list::run(env, &common, json, archived);
        }
        // `studio restore` brings an archived ledger back as a
        // finished studio — nothing appended to a live ledger until
        // the copy lands.
        Cmd::StudioRestore {
            archived,
            new_name,
            dry_run,
            json,
        } => {
            check_stage_caller(&common, env)?;
            return crate::restore::run(
                env,
                &common,
                &archived,
                new_name.as_deref(),
                dry_run,
                json,
            );
        }
        _ => {}
    }
    let base = base(env, &common)?;
    // The first message's body must not be empty, whatever its source
    // — the same rule `--text` and `--stdin` carry. Checked before the
    // dry run's read so both paths refuse alike.
    if let Cmd::StudioNew {
        ask: Some(crate::args::TextSource::File(file)),
        ..
    } = &cmd
    {
        let body = std::fs::read_to_string(file)
            .map_err(|e| Fail::refused(format!("--ask-file {}: {e}", file.display())))?;
        if body.trim().is_empty() {
            return Err(Fail::refused("the ask is empty"));
        }
    }
    // The reads — including the cross-studio `--all` forms and the
    // `studio new` dry run — append nothing (R24, D19).
    if let Some(out) = crate::hwood_read::read(&common, &cmd, env, &base) {
        return out;
    }
    if let Cmd::CheckRun {
        name,
        subset,
        verbose,
    } = cmd
    {
        return crate::check_cmd::run(&common, env, &base, name.as_deref(), &subset, verbose);
    }
    exec_event(common, cmd, env, &base)
}

/// Enforce process-ancestry and caller-role gates BEFORE `remote_doc_cli::route`
/// so `--server`/`BACKLOT_SERVER` routing cannot bypass person-only or role
/// ancestry restrictions.
fn check_cli_gates(
    cmd: &Cmd,
    common: &crate::args::Common,
    env: &Env,
    ancestry: &ProcessAncestry,
) -> Result<(), Fail> {
    use crate::args::{CardCmd, CastCmd, DesignCmd, HollywoodCmd, HouseRuleCmd, RepoNoteCmd};
    use crate::proc_guard::CliVerb;

    match cmd {
        Cmd::Approve { person, .. } => {
            ancestry.check_cli_gate(CliVerb::Approve { person }, common, env)?;
        }
        Cmd::Permit(_) | Cmd::PermsRevoke { .. } => {
            ancestry.check_cli_gate(CliVerb::PermsRevoke, common, env)?;
        }
        Cmd::Card(CardCmd::Apply { .. } | CardCmd::Cancel { .. }) => {
            ancestry.check_cli_gate(CliVerb::CardMutate, common, env)?;
        }
        Cmd::Hollywood(
            HollywoodCmd::Setup { .. }
            | HollywoodCmd::Switch { .. }
            | HollywoodCmd::SwitchCancel { .. }
            | HollywoodCmd::SwitchStatus { .. },
        ) => {
            ancestry.check_cli_gate(CliVerb::HollywoodControl, common, env)?;
        }
        Cmd::Restart { person, .. } if person == backlot_model::hollywood::HOLLYWOOD => {
            ancestry.check_cli_gate(CliVerb::HollywoodControl, common, env)?;
        }
        Cmd::HouseRule(
            HouseRuleCmd::Disable { .. }
            | HouseRuleCmd::Enable { .. }
            | HouseRuleCmd::Remove { .. },
        ) => {
            ancestry.check_cli_gate(CliVerb::HouseRuleAdmin, common, env)?;
        }
        Cmd::MachineInstall { .. } => {
            ancestry.check_cli_gate(CliVerb::MachineInstall, common, env)?;
        }
        Cmd::Server(_) => {
            ancestry.check_cli_gate(CliVerb::ServerControl, common, env)?;
        }
        Cmd::Design(DesignCmd::Sign { .. }) => {
            ancestry.check_cli_gate(CliVerb::DesignSign, common, env)?;
        }
        Cmd::StudioCheck(_) => {
            ancestry.check_cli_gate(CliVerb::StudioCheck, common, env)?;
        }
        Cmd::StudioMemberAdd { .. } => {
            ancestry.check_cli_gate(CliVerb::StudioMember, common, env)?;
        }
        Cmd::StudioCoach { .. } => {
            ancestry.check_cli_gate(CliVerb::StudioCoach, common, env)?;
        }
        Cmd::RepoNote(RepoNoteCmd::Show { .. } | RepoNoteCmd::Remove { .. }) => {
            ancestry.check_cli_gate(CliVerb::RepoNoteAdmin, common, env)?;
        }
        Cmd::StudioDelete { .. } => {
            ancestry.check_user_only("deleting a studio is the user's call", common, env)?;
        }
        Cmd::StudioPrune { .. } => {
            ancestry.check_user_only("pruning a studio is the user's call", common, env)?;
        }
        Cmd::StudioRestore { .. } => {
            ancestry.check_user_only("restoring a studio is the user's call", common, env)?;
        }
        Cmd::StudioMigrate { .. } => {
            ancestry.check_stage_caller_ancestry(common, env)?;
        }
        Cmd::Recast { .. } => {
            ancestry.check_user_only("a recast is the user's", common, env)?;
        }
        Cmd::StudioCast(CastCmd::Set { dry_run: false, .. }) => {
            ancestry.check_user_only("changing the studio cast is the user's call", common, env)?;
        }
        Cmd::StudioFinish { .. } | Cmd::StudioReopen { .. } => {
            ancestry.check_role_gate("finishing or reopening a studio is the user's call", env)?;
        }
        Cmd::StudioHold { .. }
        | Cmd::StudioUnhold
        | Cmd::StudioPark { .. }
        | Cmd::StudioUnpark { .. } => {
            ancestry.check_hold_park(common, env)?;
        }
        Cmd::Halt { .. } => {
            ancestry.check_halt(common, env)?;
        }
        Cmd::Resume { .. } => {
            ancestry.check_resume(common, env)?;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use crate::stdin_stage::STAGED_BODIES;
