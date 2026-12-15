//! Parsers for the studio-level commands: `studio new`, `req revise`,
//! `plan publish`, and the one-file message commands.

use std::path::{Path, PathBuf};

use backlot_model::correct::parse_plan_kind;
use backlot_model::event::ProgressKind;

use crate::args::*;
use crate::cli::Fail;

pub(crate) fn studio_new(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut title = None;
    let mut repo = None;
    let mut cast_file = None;
    let mut mode = None;
    let mut kind = None;
    let mut dry_run = false;
    let mut interactive = false;
    let mut init = false;
    let mut no_git = false;
    let mut machine = None;
    let mut members = Vec::new();
    let mut new_repos = Vec::new();
    let mut install = false;
    // `--ask <text>` / `--ask-file <f>` — the wizard's first message
    // to the producer; one source only.
    let mut ask_text = None;
    let mut ask_file = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--title" => title = Some(it.value("--title", U_STUDIO)?),
            _ if eq(&arg, "--title").is_some() => title = eq(&arg, "--title").map(String::from),
            "--repo" => repo = Some(it.value("--repo", U_STUDIO)?),
            _ if eq(&arg, "--repo").is_some() => repo = eq(&arg, "--repo").map(String::from),
            "--cast" => cast_file = Some(PathBuf::from(it.value("--cast", U_STUDIO)?)),
            _ if eq(&arg, "--cast").is_some() => cast_file = eq(&arg, "--cast").map(PathBuf::from),
            "--mode" => mode = Some(parse_mode(&it.value("--mode", U_STUDIO)?)?),
            _ if eq(&arg, "--mode").is_some() => {
                mode = Some(parse_mode(eq(&arg, "--mode").unwrap())?)
            }
            "--kind" => kind = Some(parse_studio_kind(&it.value("--kind", U_STUDIO)?)?),
            _ if eq(&arg, "--kind").is_some() => {
                kind = Some(parse_studio_kind(eq(&arg, "--kind").unwrap())?)
            }
            "--ask" => ask_text = Some(it.value("--ask", U_STUDIO)?),
            _ if eq(&arg, "--ask").is_some() => ask_text = eq(&arg, "--ask").map(String::from),
            "--ask-file" => ask_file = Some(PathBuf::from(it.value("--ask-file", U_STUDIO)?)),
            _ if eq(&arg, "--ask-file").is_some() => {
                ask_file = eq(&arg, "--ask-file").map(PathBuf::from)
            }
            "--dry-run" => dry_run = true,
            "--interactive" => interactive = true,
            "--init" => init = true,
            "--no-git" => no_git = true,
            "--member" => {
                let raw = it.value("--member", U_STUDIO)?;
                members.push(crate::members::parse_member_spec(&raw)?);
            }
            _ if eq(&arg, "--member").is_some() => {
                let raw = eq(&arg, "--member").unwrap_or_default();
                members.push(crate::members::parse_member_spec(raw)?);
            }
            "--new-repo" => {
                let raw = it.value("--new-repo", U_STUDIO)?;
                new_repos.push(crate::members::parse_new_repo_spec(&raw)?);
            }
            _ if eq(&arg, "--new-repo").is_some() => {
                let raw = eq(&arg, "--new-repo").unwrap_or_default();
                new_repos.push(crate::members::parse_new_repo_spec(raw)?);
            }
            "--install" => install = true,
            "--machine" => machine = Some(machine_name(it.value("--machine", U_STUDIO)?)?),
            _ if eq(&arg, "--machine").is_some() => {
                machine = Some(machine_name(
                    eq(&arg, "--machine").unwrap_or_default().to_string(),
                )?)
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    // The first message: `--ask` and `--ask-file` never combine, and
    // an empty `--ask` is refused now, as an empty `--text` is.
    if ask_text.is_some() && ask_file.is_some() {
        return Err(usage("pick one of --ask or --ask-file", U_STUDIO));
    }
    if let Some(text) = &ask_text
        && text.trim().is_empty()
    {
        return Err(usage("--ask must not be empty", U_STUDIO));
    }
    let ask = match (ask_text, ask_file) {
        (Some(text), None) => Some(TextSource::Text(text)),
        (None, Some(file)) => Some(TextSource::File(file)),
        _ => None,
    };
    if install && machine.is_none() {
        return Err(usage("--install requires --machine", U_STUDIO));
    }
    if install && dry_run {
        return Err(usage(
            "--dry-run cannot be combined with --install",
            U_STUDIO,
        ));
    }
    let has_members = !members.is_empty() || !new_repos.is_empty();
    if has_members {
        if repo.is_some() {
            return Err(usage(
                "--member/--new-repo cannot be combined with --repo",
                U_STUDIO,
            ));
        }
        if init || no_git {
            return Err(usage(
                "--member/--new-repo cannot be combined with --init or --no-git",
                U_STUDIO,
            ));
        }
        if interactive {
            return Err(usage(
                "--member/--new-repo cannot be combined with --interactive",
                U_STUDIO,
            ));
        }
        if machine.is_some() {
            return Err(Fail::refused(
                "--member/--new-repo cannot be combined with --machine; run without --machine",
            ));
        }
        crate::members::check_unique_names(&members, &new_repos)?;
    }
    if common.remote.is_some() {
        return Err(Fail::refused(
            "remote studio placement is Phase 2; create studios on the server host",
        ));
    }
    let cmd = match interactive {
        // The wizard resolves whatever the flags left unset — the
        // only pre-checks here are the ones that always hold.
        true => Cmd::StudioNew {
            title,
            repo: match repo {
                Some(r) => {
                    check_repo_absolute(&r)?;
                    Some(r)
                }
                None => None,
            },
            cast_file,
            dry_run,
            interactive: true,
            mode,
            kind,
            init,
            no_git,
            members,
            new_repos,
            ask,
            machine,
            install,
        },
        false => {
            let repo = if has_members {
                None
            } else {
                let r = repo
                    .ok_or_else(|| usage("missing --repo (or --member / --new-repo)", U_STUDIO))?;
                check_repo_absolute(&r)?;
                Some(r)
            };
            Cmd::StudioNew {
                title: Some(title.ok_or_else(|| usage("missing --title", U_STUDIO))?),
                repo,
                cast_file: Some(cast_file.ok_or_else(|| usage("missing --cast", U_STUDIO))?),
                dry_run,
                interactive: false,
                mode,
                kind,
                init,
                no_git,
                members,
                new_repos,
                ask,
                machine,
                install,
            }
        }
    };
    Ok((std::mem::take(common), cmd))
}

/// `standard|experimental` for `--mode` (R14) — the cast file's
/// `mode` accepts the same two words through `CastFile.mode`.
fn parse_mode(v: &str) -> Result<backlot_model::event::StudioMode, Fail> {
    backlot_model::correct::parse_mode(v).ok_or_else(|| {
        usage(
            format!("bad --mode '{v}', want standard|experimental"),
            U_STUDIO,
        )
    })
}

/// `fix|feature|investigate|review` for `--kind`.
fn parse_studio_kind(v: &str) -> Result<backlot_model::event::StudioKind, Fail> {
    backlot_model::correct::parse_studio_kind(v).ok_or_else(|| {
        usage(
            format!("bad --kind '{v}', want fix|feature|investigate|review"),
            U_STUDIO,
        )
    })
}

/// `studio member add (--member <spec> | --new-repo <spec>) --reason <r>`.
pub(crate) fn studio_member(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let Some(sub) = it.next() else {
        return Err(usage("missing studio member subcommand", U_STUDIO));
    };
    if sub == "-h" || sub == "--help" {
        return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
    }
    if sub != "add" {
        return Err(usage(
            format!("unknown studio member subcommand '{sub}'"),
            U_STUDIO,
        ));
    }
    let mut member = None;
    let mut new_repo = None;
    let mut repo_name = None;
    let mut reason = None;
    let mut dry_run = false;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--member" => {
                let raw = it.value("--member", U_STUDIO)?;
                member = Some(crate::members::parse_member_spec(&raw)?);
            }
            _ if eq(&arg, "--member").is_some() => {
                member = Some(crate::members::parse_member_spec(
                    eq(&arg, "--member").unwrap_or_default(),
                )?);
            }
            "--new-repo" => {
                let raw = it.value("--new-repo", U_STUDIO)?;
                new_repo = Some(crate::members::parse_new_repo_spec(&raw)?);
            }
            _ if eq(&arg, "--new-repo").is_some() => {
                new_repo = Some(crate::members::parse_new_repo_spec(
                    eq(&arg, "--new-repo").unwrap_or_default(),
                )?);
            }
            "--repo-name" => repo_name = Some(it.value("--repo-name", U_STUDIO)?),
            _ if eq(&arg, "--repo-name").is_some() => {
                repo_name = eq(&arg, "--repo-name").map(String::from)
            }
            "--reason" => reason = Some(it.value("--reason", U_STUDIO)?),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    if member.is_some() == new_repo.is_some() {
        return Err(usage(
            "pick exactly one of --member or --new-repo",
            U_STUDIO,
        ));
    }
    let Some(reason) = reason else {
        return Err(usage("missing --reason", U_STUDIO));
    };
    if reason.trim().is_empty() {
        return Err(usage("--reason must not be empty", U_STUDIO));
    }
    common_only(
        common,
        it,
        U_STUDIO,
        Cmd::StudioMemberAdd {
            member,
            new_repo,
            repo_name,
            reason,
            dry_run,
            json,
        },
    )
}

/// `backlot studio kind --kind <k> --reason <r>`: record or change the
/// studio's kind — the person's, or the producer writing down what the
/// person agreed.
pub(crate) fn studio_kind(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut kind = None;
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO_KIND)));
        }
        if common_flag(it, common, &arg, U_STUDIO_KIND)? {
            continue;
        }
        match arg.as_str() {
            "--kind" => kind = Some(parse_studio_kind(&it.value("--kind", U_STUDIO_KIND)?)?),
            _ if eq(&arg, "--kind").is_some() => {
                kind = Some(parse_studio_kind(eq(&arg, "--kind").unwrap())?)
            }
            "--reason" => reason = Some(it.value("--reason", U_STUDIO_KIND)?),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO_KIND)),
        }
    }
    let kind = kind.ok_or_else(|| usage("missing --kind", U_STUDIO_KIND))?;
    let reason = reason.ok_or_else(|| usage("missing --reason", U_STUDIO_KIND))?;
    if reason.trim().is_empty() {
        return Err(usage("--reason must not be empty", U_STUDIO_KIND));
    }
    Ok((std::mem::take(common), Cmd::StudioKind { kind, reason }))
}

/// `--repo` must be absolute: a relative path would bind the studio
/// to whatever cwd the stage happened to run from. The check runs on
/// the client; canonicalization stays with the machine that owns the
/// path — a remote `studio new` must never resolve a hub path against
/// its own filesystem.
pub(crate) fn check_repo_absolute(repo: &str) -> Result<(), Fail> {
    if !Path::new(repo).is_absolute() {
        return Err(usage(
            format!("--repo must be an absolute path, got '{repo}'"),
            U_STUDIO,
        ));
    }
    Ok(())
}

/// An existing path is canonicalized so `..` and symlink spellings of
/// one folder cannot masquerade as two; a path that does not exist yet
/// is kept as spelled. Runs where the repository lives, never on a
/// client that only names a hub path.
pub(crate) fn canonical_repo(repo: &str) -> String {
    match Path::new(repo).canonicalize() {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(_) => repo.to_string(),
    }
}

/// Absolute check plus canonicalization — the local CLI and wizard
/// path.
pub(crate) fn repo_path(repo: &str) -> Result<String, Fail> {
    check_repo_absolute(repo)?;
    Ok(canonical_repo(repo))
}

/// `studio cast show [--json]` / `studio cast set --file <toml>
/// [--dry-run] [--json]`.
pub(crate) fn studio_cast(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let Some(sub) = it.next() else {
        return Err(usage("missing studio cast subcommand", U_STUDIO_CAST));
    };
    let mut file = None;
    let mut dry_run = false;
    let mut json = false;
    let show = match sub.as_str() {
        "show" => true,
        "set" => false,
        "-h" | "--help" => return Ok((std::mem::take(common), Cmd::Help(U_STUDIO_CAST))),
        _ => {
            return Err(usage(
                format!("unknown studio cast subcommand '{sub}'"),
                U_STUDIO_CAST,
            ));
        }
    };
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO_CAST)));
        }
        if common_flag(it, common, &arg, U_STUDIO_CAST)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--dry-run" if !show => dry_run = true,
            "--file" if !show => file = Some(PathBuf::from(it.value("--file", U_STUDIO_CAST)?)),
            _ if !show && eq(&arg, "--file").is_some() => {
                file = eq(&arg, "--file").map(PathBuf::from)
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO_CAST)),
        }
    }
    if show {
        Ok((
            std::mem::take(common),
            Cmd::StudioCast(CastCmd::Show { json }),
        ))
    } else {
        Ok((
            std::mem::take(common),
            Cmd::StudioCast(CastCmd::Set {
                file: file.ok_or_else(|| usage("missing --file", U_STUDIO_CAST))?,
                dry_run,
                json,
            }),
        ))
    }
}

/// `studio finish [--reason <r>] [--force]`: the reason is optional
/// and open tasks refuse the finish — the check is the model's.
/// `--force` finishes a studio with no requirement and no tasks
/// (L5); the empty-studio guard is the CLI's.
pub(crate) fn studio_finish(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = String::new();
    let mut force = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--reason" => reason = it.value("--reason", U_STUDIO)?,
            _ if eq(&arg, "--reason").is_some() => {
                reason = eq(&arg, "--reason").map(String::from).unwrap_or_default()
            }
            "--force" => force = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    Ok((std::mem::take(common), Cmd::StudioFinish { reason, force }))
}

/// `studio reopen [--reason <r>]`: the person brings a finished studio
/// back — recasts, cast changes and new tasks work again. Refused from
/// a role terminal and by Hollywood's own command; Hollywood may ask
/// with a `reopen-studio` card.
pub(crate) fn studio_reopen(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = String::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--reason" => reason = it.value("--reason", U_STUDIO)?,
            _ if eq(&arg, "--reason").is_some() => {
                reason = eq(&arg, "--reason").map(String::from).unwrap_or_default()
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    Ok((std::mem::take(common), Cmd::StudioReopen { reason }))
}

/// `studio hold [--reason <r>]`: user or Hollywood quiets a studio's READY
/// needs-you row until new work arrives or `unhold`.
pub(crate) fn studio_hold(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        let val = if arg == "--reason" {
            Some(it.value("--reason", U_STUDIO)?)
        } else if let Some(v) = eq(&arg, "--reason") {
            Some(v.to_string())
        } else {
            return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
        };
        if let Some(r) = val {
            if r.trim().is_empty() {
                return Err(usage("--reason must not be empty", U_STUDIO));
            }
            reason = Some(r);
        }
    }
    Ok((std::mem::take(common), Cmd::StudioHold { reason }))
}

/// `studio unhold`: clear `studio.held` immediately.
pub(crate) fn studio_unhold(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
    }
    Ok((std::mem::take(common), Cmd::StudioUnhold))
}

/// `studio park [--reason <r>]`: close the quiet studio's fixed seats now.
pub(crate) fn studio_park(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        let val = if arg == "--reason" {
            Some(it.value("--reason", U_STUDIO)?)
        } else if let Some(v) = eq(&arg, "--reason") {
            Some(v.to_string())
        } else {
            return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
        };
        if let Some(r) = val {
            if r.trim().is_empty() {
                return Err(usage("--reason must not be empty", U_STUDIO));
            }
            reason = Some(r);
        }
    }
    Ok((std::mem::take(common), Cmd::StudioPark { reason }))
}

/// `studio unpark [--reason <r>]`: want producer and director again.
pub(crate) fn studio_unpark(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        let val = if arg == "--reason" {
            Some(it.value("--reason", U_STUDIO)?)
        } else if let Some(v) = eq(&arg, "--reason") {
            Some(v.to_string())
        } else {
            return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
        };
        if let Some(r) = val {
            if r.trim().is_empty() {
                return Err(usage("--reason must not be empty", U_STUDIO));
            }
            reason = Some(r);
        }
    }
    Ok((std::mem::take(common), Cmd::StudioUnpark { reason }))
}

pub(crate) fn studio_coach(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let (mut mute, mut unmute, mut reason) = (false, false, None);
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--mute" => mute = true,
            "--unmute" => unmute = true,
            "--reason" => {
                let r = it.value("--reason", U_STUDIO)?;
                if r.trim().is_empty() {
                    return Err(usage("--reason must not be empty", U_STUDIO));
                }
                reason = Some(r);
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    if mute && unmute {
        return Err(usage("pick one of --mute or --unmute", U_STUDIO));
    }
    if !mute && !unmute {
        return Err(usage("missing --mute or --unmute", U_STUDIO));
    }
    Ok((
        std::mem::take(common),
        Cmd::StudioCoach {
            muted: mute,
            reason,
        },
    ))
}

/// `studio prune [<studio> | --all-finished] [--dry-run] [--force]`:
/// one finished studio, or every finished one. The scope rules are the
/// runner's — this only collects the flags.
pub(crate) fn studio_prune(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut studio = None;
    let mut all_finished = false;
    let mut dry_run = false;
    let mut force = false;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--all-finished" => all_finished = true,
            "--dry-run" => dry_run = true,
            "--force" => force = true,
            "--json" => json = true,
            _ if arg.starts_with('-') => {
                return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
            }
            _ if studio.is_none() => studio = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    if studio.is_some() && all_finished {
        return Err(usage("give a studio or --all-finished, not both", U_STUDIO));
    }
    if studio.is_none() && !all_finished {
        return Err(usage("missing studio (or --all-finished)", U_STUDIO));
    }
    Ok((
        std::mem::take(common),
        Cmd::StudioPrune {
            studio,
            all_finished,
            dry_run,
            force,
            json,
        },
    ))
}

/// `studio delete [<studio>] [--dry-run] [--force] [--json]`:
/// positional `<studio>` is optional and falls back to `--studio` /
/// `BACKLOT_STUDIO`.
pub(crate) fn studio_delete(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut studio = None;
    let mut dry_run = false;
    let mut force = false;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            "--force" => force = true,
            "--json" => json = true,
            _ if arg.starts_with('-') => {
                return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
            }
            _ if studio.is_none() => studio = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::StudioDelete {
            studio,
            dry_run,
            force,
            json,
        },
    ))
}

/// `studio migrate [<studio> | --all] [--dry-run]` — rewrites the
/// ledger at the current schema version; appends nothing.
pub(crate) fn studio_migrate(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut studio = None;
    let mut all = false;
    let mut dry_run = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--all" => all = true,
            "--dry-run" => dry_run = true,
            _ if arg.starts_with('-') => {
                return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
            }
            _ if studio.is_none() => studio = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    if studio.is_some() && all {
        return Err(usage("give a studio or --all, not both", U_STUDIO));
    }
    if all && common.studio.is_some() {
        return Err(usage("--all and --studio do not mix", U_STUDIO));
    }
    Ok((
        std::mem::take(common),
        Cmd::StudioMigrate {
            studio,
            all,
            dry_run,
        },
    ))
}

/// `studio list [--json] [--archived]` — every studio under every
/// core's state directory, or the ledgers under `archive/`;
/// read-only, so no studio name is required. Its own help says what
/// the default read covers and how `--remote <host>` widens it.
pub(crate) fn studio_list(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut json = false;
    let mut archived = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO_LIST)));
        }
        if common_flag(it, common, &arg, U_STUDIO_LIST)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--archived" => archived = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO_LIST)),
        }
    }
    Ok((std::mem::take(common), Cmd::StudioList { json, archived }))
}

/// `studio restore <archived-name> [--name <new-name>] [--dry-run]`
/// (L7, M3): the positional names the `archive/<id>-<stamp>` entry.
/// The rename flag is `--name`, not `--as`: `--as` is every command's
/// caller role, so a second meaning would collide with `--as user`.
pub(crate) fn studio_restore(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut archived = None;
    let mut new_name = None;
    let mut dry_run = false;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STUDIO)));
        }
        if common_flag(it, common, &arg, U_STUDIO)? {
            continue;
        }
        match arg.as_str() {
            "--name" => new_name = Some(it.value("--name", U_STUDIO)?),
            _ if eq(&arg, "--name").is_some() => new_name = eq(&arg, "--name").map(String::from),
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            _ if arg.starts_with('-') => {
                return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO));
            }
            _ if archived.is_none() => archived = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STUDIO)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::StudioRestore {
            archived: archived.ok_or_else(|| usage("missing <archived-name>", U_STUDIO))?,
            new_name,
            dry_run,
            json,
        },
    ))
}

pub(crate) fn req_revise(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut src = Source::default();
    let mut summary = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_REQ)));
        }
        if common_flag(it, common, &arg, U_REQ)? {
            continue;
        }
        if src.flag(it, &arg, U_REQ)? {
            continue;
        }
        match arg.as_str() {
            "--summary" => summary = Some(it.value("--summary", U_REQ)?),
            _ if eq(&arg, "--summary").is_some() => {
                summary = eq(&arg, "--summary").map(String::from)
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_REQ)),
        }
    }
    // `--text` exists only for `tell`; `req revise` takes `--file`
    // or `--stdin` (G2).
    if src.text.is_some() {
        return Err(usage("--text does not apply to req revise", U_REQ));
    }
    Ok((
        std::mem::take(common),
        Cmd::ReqRevise {
            source: src.one(U_REQ)?,
            summary: summary.ok_or_else(|| usage("missing --summary", U_REQ))?,
        },
    ))
}

pub(crate) fn plan_publish(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut kind = None;
    let mut file = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_PLAN)));
        }
        if common_flag(it, common, &arg, U_PLAN)? {
            continue;
        }
        match arg.as_str() {
            "--kind" => {
                let v = it.value("--kind", U_PLAN)?;
                kind = Some(
                    parse_plan_kind(&v)
                        .ok_or_else(|| usage(format!("bad --kind '{v}'"), U_PLAN))?,
                )
            }
            _ if eq(&arg, "--kind").is_some() => {
                let v = eq(&arg, "--kind").unwrap();
                kind = Some(
                    parse_plan_kind(v).ok_or_else(|| usage(format!("bad --kind '{v}'"), U_PLAN))?,
                )
            }
            "--file" => file = Some(PathBuf::from(it.value("--file", U_PLAN)?)),
            _ if eq(&arg, "--file").is_some() => file = eq(&arg, "--file").map(PathBuf::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_PLAN)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::PlanPublish {
            plan_kind: kind.ok_or_else(|| usage("missing --kind", U_PLAN))?,
            file: file.ok_or_else(|| usage("missing --file", U_PLAN))?,
        },
    ))
}

/// `backlot guide [<topic>] [--grep <word>] [--full]` — one optional
/// topic positional and optional flags, any of them together. No studio
/// is needed: the docs are compiled into the binary.
pub(crate) fn guide(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut topic = None;
    let mut grep = None;
    let mut full = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_GUIDE)));
        }
        if common_flag(it, common, &arg, U_GUIDE)? {
            continue;
        }
        match arg.as_str() {
            "--grep" => grep = Some(it.value("--grep", U_GUIDE)?),
            "--full" => full = true,
            _ if eq(&arg, "--grep").is_some() => grep = eq(&arg, "--grep").map(String::from),
            _ if arg.starts_with('-') => {
                return Err(usage(format!("unexpected argument '{arg}'"), U_GUIDE));
            }
            _ if topic.is_none() => topic = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_GUIDE)),
        }
    }
    Ok((std::mem::take(common), Cmd::Guide { topic, grep, full }))
}

/// Commands taking only common flags (`stage start`, `stage run`).
pub(crate) fn common_only(
    common: &mut Common,
    it: &mut It,
    u: &'static str,
    cmd: Cmd,
) -> Result<(Common, Cmd), Fail> {
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(u)));
        }
        if common_flag(it, common, &arg, u)? {
            continue;
        }
        return Err(usage(format!("unexpected argument '{arg}'"), u));
    }
    Ok((std::mem::take(common), cmd))
}

/// `backlot halt --reason <text>`: any studio role or `user` can halt the line.
pub(crate) fn halt(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_HALT)));
        }
        if common_flag(it, common, &arg, U_HALT)? {
            continue;
        }
        match arg.as_str() {
            "--reason" => reason = Some(it.value("--reason", U_HALT)?),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_HALT)),
        }
    }
    let reason = reason.ok_or_else(|| usage("missing --reason", U_HALT))?;
    if reason.trim().is_empty() {
        return Err(usage("--reason must not be empty", U_HALT));
    }
    Ok((std::mem::take(common), Cmd::Halt { reason }))
}

/// `backlot resume [--note <text>] [--false-positive]`.
pub(crate) fn resume(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut note = None;
    let mut false_positive = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_RESUME)));
        }
        if common_flag(it, common, &arg, U_RESUME)? {
            continue;
        }
        match arg.as_str() {
            "--note" => note = Some(it.value("--note", U_RESUME)?),
            _ if eq(&arg, "--note").is_some() => note = eq(&arg, "--note").map(String::from),
            "--false-positive" => false_positive = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_RESUME)),
        }
    }
    if let Some(n) = &note
        && n.trim().is_empty()
    {
        return Err(usage("--note must not be empty", U_RESUME));
    }
    Ok((
        std::mem::take(common),
        Cmd::Resume {
            note,
            false_positive,
        },
    ))
}

/// `stage watch`: common flags plus an optional `--target` and
/// `--restart`.
pub(crate) fn stage_watch(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut target = None;
    let mut restart = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_STAGE)));
        }
        if common_flag(it, common, &arg, U_STAGE)? {
            continue;
        }
        match arg.as_str() {
            "--target" => target = Some(it.value("--target", U_STAGE)?),
            _ if eq(&arg, "--target").is_some() => target = eq(&arg, "--target").map(String::from),
            "--restart" => restart = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_STAGE)),
        }
    }
    Ok((std::mem::take(common), Cmd::StageWatch { target, restart }))
}

/// `stage service`: `--print` (the default) or `--write`, the common
/// `--session`, and no `--remote` — a systemd user unit runs on the
/// local host.
pub(crate) fn stage_service(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    service_cmd(common, it, U_STAGE, |write| Cmd::StageService { write })
}

/// `server service`: `--print` (the default) or `--write`, the common
/// `--session`, and no `--remote`.
pub(crate) fn server_service(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    service_cmd(common, it, U_SERVER, |write| {
        Cmd::Server(ServerCmd::Service { write })
    })
}

fn service_cmd(
    common: &mut Common,
    it: &mut It,
    u: &'static str,
    make: impl FnOnce(bool) -> Cmd,
) -> Result<(Common, Cmd), Fail> {
    let mut print = false;
    let mut write = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(u)));
        }
        if common_flag(it, common, &arg, u)? {
            continue;
        }
        match arg.as_str() {
            "--print" => print = true,
            "--write" => write = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), u)),
        }
    }
    if print && write {
        return Err(usage("give --print or --write, not both", u));
    }
    if common.remote.is_some() {
        return Err(usage(
            "--remote does not apply: a systemd --user unit runs on the local host",
            u,
        ));
    }
    Ok((std::mem::take(common), make(write)))
}

/// `server adopt [--dry-run] [--stop-stages] [--core <id>]`.
pub(crate) fn server_adopt(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut dry_run = false;
    let mut stop_stages = false;
    let mut core = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_SERVER)));
        }
        if common_flag(it, common, &arg, U_SERVER)? {
            continue;
        }
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            "--stop-stages" => stop_stages = true,
            "--core" => core = Some(it.value("--core", U_SERVER)?),
            _ if eq(&arg, "--core").is_some() => core = eq(&arg, "--core").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_SERVER)),
        }
    }
    if common.remote.is_some() {
        return Err(usage(
            "--remote does not apply: server adopt runs on the local host",
            U_SERVER,
        ));
    }
    Ok((
        std::mem::take(common),
        Cmd::Server(ServerCmd::Adopt {
            dry_run,
            stop_stages,
            core,
        }),
    ))
}

/// Commands taking just `--file`.
pub(crate) fn one_file(
    common: &mut Common,
    it: &mut It,
    u: &'static str,
    make: impl FnOnce(PathBuf) -> Cmd,
) -> Result<(Common, Cmd), Fail> {
    let mut file = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(u)));
        }
        if common_flag(it, common, &arg, u)? {
            continue;
        }
        match arg.as_str() {
            "--file" => file = Some(PathBuf::from(it.value("--file", u)?)),
            _ if eq(&arg, "--file").is_some() => file = eq(&arg, "--file").map(PathBuf::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), u)),
        }
    }
    Ok((
        std::mem::take(common),
        make(file.ok_or_else(|| usage("missing --file", u))?),
    ))
}

pub(crate) fn report(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    // `report show --studio <s> --file <relpath>` (G3) is the
    // read-only stream; a first `show` word takes that branch and
    // the actor's `--node` form keeps its own parse below.
    if it.peek() == Some("show") {
        let _ = it.next();
        return report_show(common, it);
    }
    let mut node = None;
    let mut file = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_REPORT)));
        }
        if common_flag(it, common, &arg, U_REPORT)? {
            continue;
        }
        match arg.as_str() {
            "--node" => node = Some(it.value("--node", U_REPORT)?),
            _ if eq(&arg, "--node").is_some() => node = eq(&arg, "--node").map(String::from),
            "--file" => file = Some(PathBuf::from(it.value("--file", U_REPORT)?)),
            _ if eq(&arg, "--file").is_some() => file = eq(&arg, "--file").map(PathBuf::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_REPORT)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Report {
            node: node.ok_or_else(|| usage("missing --node", U_REPORT))?,
            file: file.ok_or_else(|| usage("missing --file", U_REPORT))?,
        },
    ))
}

/// `report show`: `--file` plus the common flags only (`--studio`
/// names the studio); `--node` is the actor form's and stays out.
fn report_show(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut file = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_REPORT)));
        }
        if common_flag(it, common, &arg, U_REPORT)? {
            continue;
        }
        match arg.as_str() {
            "--file" => file = Some(PathBuf::from(it.value("--file", U_REPORT)?)),
            _ if eq(&arg, "--file").is_some() => file = eq(&arg, "--file").map(PathBuf::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_REPORT)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::ReportShow {
            file: file.ok_or_else(|| usage("missing --file", U_REPORT))?,
        },
    ))
}

/// `msg show <seq> [--json]`: `<seq>` or `#<seq>`, plus `--json` and
/// common flags.
pub(crate) fn msg(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let Some(sub) = it.next() else {
        return Err(usage("missing msg subcommand", U_MSG));
    };
    match sub.as_str() {
        "show" => msg_show(common, it),
        "-h" | "--help" => Ok((std::mem::take(common), Cmd::Help(U_MSG))),
        _ => Err(usage(format!("unknown msg subcommand '{sub}'"), U_MSG)),
    }
}

fn msg_show(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut seq = None;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_MSG)));
        }
        if common_flag(it, common, &arg, U_MSG)? {
            continue;
        }
        if arg == "--json" {
            json = true;
            continue;
        }
        if !arg.starts_with('-') && seq.is_none() {
            let parsed = arg
                .strip_prefix('#')
                .unwrap_or(arg.as_str())
                .parse::<u64>()
                .map_err(|_| usage(format!("bad seq '{arg}', want <seq>"), U_MSG))?;
            seq = Some(parsed);
        } else {
            return Err(usage(format!("unexpected argument '{arg}'"), U_MSG));
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::MsgShow {
            seq: seq.ok_or_else(|| usage("missing <seq>", U_MSG))?,
            json,
        },
    ))
}

pub(crate) fn tell(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut role = None;
    let mut src = Source::default();
    let mut text = None;
    let mut ask = false;
    let mut note = false;
    let mut answer = None;
    let mut about: Option<String> = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_TELL)));
        }
        if common_flag(it, common, &arg, U_TELL)? {
            continue;
        }
        if src.flag(it, &arg, U_TELL)? {
            continue;
        }
        match arg.as_str() {
            "--ask" => ask = true,
            "--note" => note = true,
            "--answer" => {
                let v = it
                    .next()
                    .ok_or_else(|| usage("missing <seq> after --answer", U_TELL))?;
                let parsed = v
                    .strip_prefix('#')
                    .unwrap_or(v.as_str())
                    .parse::<u64>()
                    .map_err(|_| usage(format!("bad answer seq '{v}'"), U_TELL))?;
                answer = Some(parsed);
            }
            "--about" => {
                let value = it
                    .next()
                    .ok_or_else(|| usage("missing <studio> after --about", U_TELL))?;
                if about.replace(value).is_some() {
                    return Err(usage("--about given twice", U_TELL));
                }
            }
            _ if arg.starts_with('-') => {
                return Err(usage(format!("unexpected argument '{arg}'"), U_TELL));
            }
            _ if role.is_none() => role = Some(arg),
            _ if text.is_none() => text = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_TELL)),
        }
    }
    // `tell hollywood` is the user's line to the overseer — its own
    // ledger, no file, no studio. `--text` and `--stdin` carry lines
    // cleanly across multi-line/argv boundaries (G2 / D17a).
    if role.as_deref() == Some("hollywood") {
        if ask || note || answer.is_some() {
            return Err(usage(
                "--ask, --note and --answer do not apply to tell hollywood",
                U_TELL,
            ));
        }
        if src.file.is_some() {
            return Err(usage("--file does not apply to tell hollywood", U_TELL));
        }
        let source = if let Some(t) = text {
            if src.text.is_some() || src.stdin {
                return Err(usage("give the text once, not twice", U_TELL));
            }
            if t.trim().is_empty() {
                return Err(usage("the text must not be empty", U_TELL));
            }
            TextSource::Text(t)
        } else if src.text.is_none() && !src.stdin {
            return Err(usage("missing <text>", U_TELL));
        } else {
            if let Some(ref t) = src.text
                && t.trim().is_empty()
            {
                return Err(usage("the text must not be empty", U_TELL));
            }
            src.one(U_TELL)?
        };
        return Ok((std::mem::take(common), Cmd::TellHollywood { source, about }));
    }
    if about.is_some() {
        return Err(usage("--about applies only to tell hollywood", U_TELL));
    }
    if let Some(extra) = text {
        return Err(usage(format!("unexpected argument '{extra}'"), U_TELL));
    }
    if ask && note {
        return Err(usage("pick at most one of --ask and --note", U_TELL));
    }
    Ok((
        std::mem::take(common),
        Cmd::Tell {
            role: role.ok_or_else(|| usage("missing role", U_TELL))?,
            source: src.one(U_TELL)?,
            ask,
            note,
            answer,
        },
    ))
}

/// `progress (<line> | --file <f> | --text <msg> | --stdin)`: one-line progress note.
pub(crate) fn progress(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut src = Source::default();
    let mut line = None;
    let mut kind = ProgressKind::Note;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_PROGRESS)));
        }
        if common_flag(it, common, &arg, U_PROGRESS)? {
            continue;
        }
        if arg == "--kind" {
            let value = it
                .next()
                .ok_or_else(|| usage("--kind needs a value", U_PROGRESS))?;
            kind = ProgressKind::parse(&value)
                .ok_or_else(|| usage(format!("unknown progress kind '{value}'"), U_PROGRESS))?;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--kind=") {
            kind = ProgressKind::parse(value)
                .ok_or_else(|| usage(format!("unknown progress kind '{value}'"), U_PROGRESS))?;
            continue;
        }
        if src.flag(it, &arg, U_PROGRESS)? {
            continue;
        }
        match arg.as_str() {
            _ if arg.starts_with('-') => {
                return Err(usage(format!("unexpected argument '{arg}'"), U_PROGRESS));
            }
            _ if line.is_none() => line = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_PROGRESS)),
        }
    }
    let has_flag_src = src.file.is_some() || src.text.is_some() || src.stdin;
    let source = match (line, has_flag_src) {
        (Some(_), true) => {
            return Err(usage(
                "give a positional line or --file/--text/--stdin, not both",
                U_PROGRESS,
            ));
        }
        (Some(text), false) => {
            if text.trim().is_empty() {
                return Err(usage("progress line must not be empty", U_PROGRESS));
            }
            TextSource::Text(text)
        }
        (None, _) => src.one(U_PROGRESS)?,
    };
    Ok((std::mem::take(common), Cmd::Progress { source, kind }))
}

/// `runners [--json]` — the detection table or its G4 document.
pub(crate) fn runners(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_RUNNERS)));
        }
        if common_flag(it, common, &arg, U_RUNNERS)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_RUNNERS)),
        }
    }
    Ok((std::mem::take(common), Cmd::Runners { json }))
}

/// `repos [--json] [--from <dir>] [--all]` — the G4 directory listing.
/// Dot-directories are hidden unless `--all` asks for them.
pub(crate) fn repos(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut json = false;
    let mut from = None;
    let mut all = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_REPOS)));
        }
        if common_flag(it, common, &arg, U_REPOS)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--from" => from = Some(it.value("--from", U_REPOS)?),
            _ if eq(&arg, "--from").is_some() => from = eq(&arg, "--from").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_REPOS)),
        }
    }
    Ok((std::mem::take(common), Cmd::Repos { json, from, all }))
}

/// `ask --file <f>` or `ask --run [--why <text>] (-- <prog> <args...> | "<cmd>")`.
pub(crate) fn ask(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    // `ask acknowledged --person <role> --target <seq>` is the user's
    // receipt for a person question — not the role's `ask --file` flow.
    if it
        .peek()
        .is_some_and(|a| a == "acknowledged" || a == "acknowledge")
    {
        it.next();
        let mut role = None;
        let mut target = None;
        while let Some(arg) = it.next() {
            if common_flag(it, common, &arg, U_ASK)? {
                continue;
            }
            match arg.as_str() {
                "--person" => role = Some(it.value("--person", U_ASK)?),
                "--target" => {
                    target =
                        Some(it.value("--target", U_ASK)?.parse::<u64>().map_err(|_| {
                            usage("--target must be a message sequence number", U_ASK)
                        })?)
                }
                _ if eq(&arg, "--person").is_some() => {
                    role = eq(&arg, "--person").map(String::from)
                }
                _ if eq(&arg, "--target").is_some() => {
                    target = eq(&arg, "--target").and_then(|v| v.parse::<u64>().ok())
                }
                _ => return Err(usage(format!("unexpected argument '{arg}'"), U_ASK)),
            }
        }
        return Ok((
            std::mem::take(common),
            Cmd::AskAcknowledge {
                role: role.ok_or_else(|| usage("missing --person", U_ASK))?,
                target: target.ok_or_else(|| usage("missing or bad --target", U_ASK))?,
            },
        ));
    }
    let mut file = None;
    let mut run = false;
    let mut evidence = false;
    let mut remote: Option<String> = None;
    let mut prompt = None;
    let mut advise = None;
    let mut why = None;
    let mut cwd = None;
    let mut raw_cmd = None;
    let mut run_argv = Vec::new();
    while let Some(arg) = it.next() {
        if arg == "--" {
            if !run {
                return Err(usage(
                    "unexpected `--` (pass --run for outward commands)",
                    U_ASK,
                ));
            }
            while let Some(a) = it.next() {
                run_argv.push(a);
            }
            break;
        }
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_ASK)));
        }
        // Handle `ask --remote` before `common_flag`, which otherwise consumes
        // `--remote <target>` as the transport target on non-ask subcommands.
        if arg == "--remote" {
            remote = Some(it.value("--remote", U_ASK)?);
            continue;
        }
        if let Some(v) = eq(&arg, "--remote") {
            remote = Some(v.to_string());
            continue;
        }
        if common_flag(it, common, &arg, U_ASK)? {
            continue;
        }
        match arg.as_str() {
            "--file" => file = Some(PathBuf::from(it.value("--file", U_ASK)?)),
            _ if eq(&arg, "--file").is_some() => file = eq(&arg, "--file").map(PathBuf::from),
            "--run" => run = true,
            "--evidence" => evidence = true,
            "--prompt" => prompt = Some(it.value("--prompt", U_ASK)?),
            _ if eq(&arg, "--prompt").is_some() => prompt = eq(&arg, "--prompt").map(String::from),
            "--advise" => advise = Some(it.value("--advise", U_ASK)?),
            _ if eq(&arg, "--advise").is_some() => advise = eq(&arg, "--advise").map(String::from),
            "--cwd" => cwd = Some(PathBuf::from(it.value("--cwd", U_ASK)?)),
            _ if eq(&arg, "--cwd").is_some() => cwd = eq(&arg, "--cwd").map(PathBuf::from),
            "--why" => why = Some(it.value("--why", U_ASK)?),
            _ if eq(&arg, "--why").is_some() => why = eq(&arg, "--why").map(String::from),
            _ if run && raw_cmd.is_none() && !arg.starts_with('-') => raw_cmd = Some(arg),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_ASK)),
        }
    }
    let modes = usize::from(file.is_some())
        + usize::from(run)
        + usize::from(remote.is_some())
        + usize::from(prompt.is_some());
    if modes > 1 {
        return Err(usage(
            "pick one of --file, --run, --remote, or --prompt",
            U_ASK,
        ));
    }
    if advise.is_some() && prompt.is_none() {
        return Err(usage("--advise needs --prompt", U_ASK));
    }
    if let Some(ref w) = why
        && w.trim().is_empty()
    {
        return Err(usage("--why must not be empty", U_ASK));
    }
    if matches!(cwd.as_deref(), Some(p) if p.as_os_str().is_empty()) {
        return Err(usage("--cwd must not be empty", U_ASK));
    }
    if cwd.is_some() && !run {
        return Err(usage("--cwd needs --run", U_ASK));
    }
    if evidence && !run {
        return Err(usage("--evidence needs --run", U_ASK));
    }
    if let Some(role) = prompt {
        let advise = advise.ok_or_else(|| usage("missing --advise", U_ASK))?;
        let advise = match advise.as_str() {
            "allow" => backlot_model::event::ApprovalDecision::Allow,
            "deny" => backlot_model::event::ApprovalDecision::Deny,
            _ => return Err(usage("--advise must be allow or deny", U_ASK)),
        };
        let why = why.ok_or_else(|| usage("missing --why", U_ASK))?;
        return Ok((std::mem::take(common), Cmd::AskPrompt { role, advise, why }));
    }
    if let Some(raw_hosts) = remote {
        let mut set = std::collections::BTreeSet::new();
        for part in raw_hosts.split(',') {
            let h = crate::guard_remote::normalize_host(part.trim())
                .ok_or_else(|| usage(format!("bad remote host '{}'", part.trim()), U_ASK))?;
            set.insert(h);
        }
        if set.is_empty() {
            return Err(usage("missing host after --remote", U_ASK));
        }
        return Ok((
            std::mem::take(common),
            Cmd::AskRemote {
                hosts: set.into_iter().collect(),
                why,
            },
        ));
    }
    if !run {
        let file = file.ok_or_else(|| usage("missing --file", U_ASK))?;
        return Ok((std::mem::take(common), Cmd::Ask { file }));
    }
    let argv = if !run_argv.is_empty() {
        if raw_cmd.is_some() {
            return Err(usage(
                "pick either `-- <prog> ...` or a command string, not both",
                U_ASK,
            ));
        }
        run_argv
    } else if let Some(cmd_str) = raw_cmd {
        let parsed = crate::guard_shell_lex::split_shell_segments_checked(&cmd_str)
            .map_err(|r| Fail::refused(format!("invalid outward command: {r}")))?;
        if !parsed.nested.is_empty() || parsed.segments.len() != 1 {
            return Err(Fail::refused("ask --run expects a single simple command"));
        }
        parsed.segments.into_iter().next().unwrap_or_default()
    } else {
        return Err(usage("missing command after --run", U_ASK));
    };
    if argv.is_empty() {
        return Err(usage("missing command after --run", U_ASK));
    }
    Ok((
        std::mem::take(common),
        Cmd::AskRun {
            argv,
            why,
            cwd,
            command: None,
            evidence,
        },
    ))
}

/// `--machine <name>`: refused before anything is recorded when the name
/// could not be a machine (see `cli::valid_machine_name`).
fn machine_name(name: String) -> Result<String, Fail> {
    if crate::cli::valid_machine_name(&name) {
        Ok(name)
    } else {
        Err(usage(
            format!(
                "bad machine name '{name}': want [A-Za-z0-9._-]{{1,64}} starting with a letter or digit"
            ),
            U_STUDIO,
        ))
    }
}

pub(crate) fn machine_install(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut machine = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_MACHINE)));
        }
        if common_flag(it, common, &arg, U_MACHINE)? {
            continue;
        }
        if arg.starts_with('-') || machine.is_some() {
            return Err(usage(format!("unexpected argument '{arg}'"), U_MACHINE));
        }
        machine = Some(arg);
    }
    let raw = machine.ok_or_else(|| usage("missing <machine>", U_MACHINE))?;
    if !crate::cli::valid_machine_name(&raw) {
        return Err(usage(
            format!(
                "bad machine name '{raw}': want [A-Za-z0-9._-]{{1,64}} starting with a letter or digit"
            ),
            U_MACHINE,
        ));
    }
    Ok((std::mem::take(common), Cmd::MachineInstall { machine: raw }))
}
