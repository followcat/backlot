//! The `studio new --dry-run` check (D19): everything `studio new`
//! itself would refuse — the cast file's own rules — plus what only
//! a dry run can ask: the name is free, the bound path's shape is
//! bindable, every named runner is supported and installed, and the
//! caps can seat the fixed roles. Nothing studio-side is recorded;
//! the `[runner_env]` PATH write a seated runner's launch needs is
//! machine config — a dry run applies it exactly like `studio new`
//! does, never overwriting an existing PATH. `hollywood propose
//! studio-new` accepts only a draft that passes.

use std::path::Path;

use backlot_model::members::{MemberSpec, NewRepoSpec};

use crate::cli::{Env, Fail, check_studio_name};
use crate::commands::read_cast;
pub use crate::paths::Binding;
use crate::store;

fn check_name_free(base: &Path, name: &str) -> Result<(), Fail> {
    check_studio_name(name)
        .map_err(|_| Fail::usage(format!("bad studio name '{name}': want [a-z0-9_-]{{1,16}}")))?;
    // `hollywood` names the overseer's ledger beside `studios/` —
    // a studio can never take it (D13).
    if name == "hollywood" {
        return Err(Fail::refused(
            "the name 'hollywood' is reserved for the overseer",
        ));
    }
    if store::studio_dir(base, name).join("events.jsonl").is_file() {
        return Err(Fail::refused(format!(
            "a studio named '{name}' already exists"
        )));
    }
    Ok(())
}

fn check_cast_and_runners(
    base: &Path,
    cast_path: &Path,
    env: &Env,
    disallow_checks: bool,
    machine: bool,
) -> Result<(), Fail> {
    let cast = read_cast(cast_path)?;
    // The check declarations compile here too — a broken `run` would
    // be the stage's first attention otherwise. Declared checks need
    // one repository (D10) — a workspace or a no-git studio has none
    // to detach a check worktree from.
    crate::checks::declarations(&cast.check_env, &cast.checks, cast.check_timeout_s)?;
    crate::guard::validate_cast_readonly_roots(&cast.readonly_roots, Some(base), env)
        .map_err(Fail::refused)?;
    if !cast.checks.is_empty() && disallow_checks {
        return Err(Fail::refused(
            "[[checks]] need a single git repository — a workspace or no-git studio cannot run them",
        ));
    }
    // Every runner the draft names must have an adapter and (for hub studios)
    // a launch file that resolves under the PATH a launch gets.
    let named = crate::commands::cast_runners(&cast);
    check_runners_for(base, &named, env, machine)?;
    Ok(())
}

/// The draft, checked end to end. `base` is the state directory the
/// studio would live under; `init`/`no_git` are the `--init`/`--no-git`
/// flags, which only a plain directory may use.
pub fn check(
    base: &Path,
    name: &str,
    repo: &str,
    cast_path: &Path,
    env: &Env,
    init: bool,
    no_git: bool,
) -> Result<Binding, Fail> {
    check_for_machine(base, name, repo, cast_path, env, init, no_git, false)
}

/// Validate studio name syntax, reserved names (`hollywood`, and `bin` on
/// `--machine`), and uniqueness under `base` before touching the machine or disk.
pub(crate) fn check_studio_slot(base: &Path, name: &str, machine: bool) -> Result<(), Fail> {
    check_name_free(base, name)?;
    if machine && name == crate::workareas::RESERVED_MACHINE_STUDIO {
        return Err(Fail::refused(
            "studio name 'bin' is reserved for machine studios (shared binary dir .../remote/bin)",
        ));
    }
    Ok(())
}

/// [`check`] with explicit `machine` placement: a machine studio validates
/// hub-resident repos only when present locally and never probes or writes hub
/// runner PATHs into `<hub base>/config.toml`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_for_machine(
    base: &Path,
    name: &str,
    repo: &str,
    cast_path: &Path,
    env: &Env,
    init: bool,
    no_git: bool,
    machine: bool,
) -> Result<Binding, Fail> {
    check_studio_slot(base, name, machine)?;
    // The check runs where the repository lives; a remote draft never
    // canonicalizes a hub path against the client.
    let repo = crate::args_studio::canonical_repo(repo);
    let binding = if machine && !Path::new(&repo).is_dir() {
        crate::paths::Binding::default()
    } else {
        crate::paths::check(&repo, init, no_git)?
    };
    check_cast_and_runners(
        base,
        cast_path,
        env,
        binding.no_git || !binding.members.is_empty(),
        machine,
    )?;
    Ok(binding)
}

/// Check a `--member` / `--new-repo` draft without touching disk or fetching,
/// returning formatted plan lines.
pub(crate) fn check_plan(
    base: &Path,
    name: &str,
    members: &[MemberSpec],
    new_repos: &[NewRepoSpec],
    cast_path: &Path,
    env: &Env,
) -> Result<Vec<String>, Fail> {
    check_name_free(base, name)?;
    crate::members::check_target_absent(base, name)?;
    let mut git = crate::gitcmd::real_git;
    let plan = crate::members::inspect_plan(&mut git, members, new_repos)?;
    // `--member`/`--new-repo` never combine with `--machine`.
    check_cast_and_runners(base, cast_path, env, true, false)?;
    Ok(plan)
}

/// The runner half of the `studio new --dry-run` check, shared with
/// `backlot recast` and a recast card's proposal: every named runner
/// has an adapter, seated ones detection reached only outside the
/// inherited PATH earn their `[runner_env]` write, and the launch PATH
/// resolves each one. An existing PATH is never rewritten. A studio
/// on a remote machine (`machine == true`) skips the hub-local PATH
/// probing and `[runner_env]` writes: its runners live on the machine.
pub(crate) fn check_runners_for(
    base: &Path,
    named: &std::collections::BTreeSet<String>,
    env: &Env,
    machine: bool,
) -> Result<(), Fail> {
    for runner in named {
        if !crate::runners::supported(runner) {
            return Err(Fail::refused(format!(
                "runner '{runner}' is not supported (supported: fake, claude, codex, devin, opencode, cursor, cmd, cline, agy)"
            )));
        }
    }
    if machine {
        return Ok(());
    }
    let scope = crate::runners::detect::scope(env);
    let mut stderr = std::io::stderr();
    crate::wizard_paths::ensure_runner_paths(
        base,
        named,
        env,
        &mut |runner| crate::runners::detect::find(runner, &scope),
        &mut stderr,
    )?;
    // A configured `[runner_env.<runner>]` PATH is the whole launch
    // PATH, and without one detection's order stands — the picker's
    // "detected" list and this check answer the same way.
    let config_text = std::fs::read_to_string(base.join("config.toml")).unwrap_or_default();
    for runner in named {
        crate::runners::resolve::launch_binary(runner, &config_text, &scope)
            .map_err(Fail::refused)?;
    }
    Ok(())
}

/// Dry-run notes when a cast requests `"worktree"` on runners whose
/// `"worktree"` and `"standard"` profiles emit the same settings/flags.
pub(crate) fn dry_run_notes(cast_path: &Path) -> Result<Vec<String>, Fail> {
    let cast = read_cast(cast_path)?;
    let mut by_runner: Vec<(String, Vec<String>)> = Vec::new();
    let mut record = |role: &str, runner: &str, profile: &str| {
        if profile == "worktree" && crate::runners::IDENTICAL_WORKTREE_RUNNERS.contains(&runner) {
            if let Some((_, roles)) = by_runner.iter_mut().find(|(r, _)| r == runner) {
                roles.push(role.to_string());
            } else {
                by_runner.push((runner.to_string(), vec![role.to_string()]));
            }
        }
    };
    record(
        "producer",
        &cast.producer.runner,
        &cast.producer.permission_profile,
    );
    record(
        "director",
        &cast.director.runner,
        &cast.director.permission_profile,
    );
    record(
        "writer",
        &cast.writer.runner,
        &cast.writer.permission_profile,
    );
    for c in &cast.candidates {
        record(&c.name, &c.runner, &c.permission_profile);
    }
    let mut notes: Vec<String> = by_runner
        .into_iter()
        .map(|(runner, roles)| {
            format!(
                "permission_profile = \"worktree\" is identical to \"standard\" on {runner} ({})",
                roles.join(", ")
            )
        })
        .collect();
    if !cast.compaction.is_empty() {
        let roles = backlot_model::event::RoleConfigs {
            producer: cast.producer,
            director: cast.director,
            writer: cast.writer,
            supervisor: cast.supervisor,
        };
        notes.extend(backlot_model::compaction::unsupported_runner_notes(
            &roles,
            &cast.candidates,
            &cast.compaction,
        ));
    }
    Ok(notes)
}

#[cfg(test)]
mod review_tests {
    use std::fs;

    use crate::cli::Env;
    use crate::test_support::TestDir;

    use super::check;

    #[test]
    fn m13_draft_check_refuses_forbidden_readonly_roots() {
        let dir = TestDir::new("m13-draft-readonly");
        let state = dir.join("state");
        let home = dir.join("home");
        let repo = dir.join("repo");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(home.join(".ssh")).unwrap();
        fs::create_dir_all(&repo).unwrap();

        let mut env = Env::default();
        env.vars
            .insert("HOME".into(), home.to_string_lossy().into_owned());
        env.vars.insert(
            "BACKLOT_STATE_DIR".into(),
            state.to_string_lossy().into_owned(),
        );

        for bad_root in [home.clone(), home.join(".ssh"), state.clone()] {
            let cast_path = dir.join("cast.toml");
            let cast_text = format!(
                "readonly_roots = [\"{}\"]\n{}",
                bad_root.display(),
                crate::draft_tests::FAKE_CAST
            );
            fs::write(&cast_path, cast_text).unwrap();
            let err = check(
                &state,
                "shop",
                repo.to_str().unwrap(),
                &cast_path,
                &env,
                false,
                true,
            )
            .expect_err(&format!(
                "draft::check must refuse forbidden readonly_root {}",
                bad_root.display()
            ));
            assert!(
                err.message().contains("readonly_roots")
                    || err.message().contains("forbidden")
                    || err.message().contains("state"),
                "unexpected error for {}: {}",
                bad_root.display(),
                err.message()
            );
        }
    }
}
