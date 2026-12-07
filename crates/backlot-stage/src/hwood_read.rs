//! The cross-studio reads Hollywood and the user share: `card list`,
//! `status --all` and `records --all`/`--studio` (R24).

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::state::StudioState;

use crate::args::{Cmd, Common};
use crate::cli::{Env, Fail};
use crate::config;
use crate::hrender;
use crate::hwood::{base_of, store_fail};
use crate::render;
use crate::store::{self, StoreError};

/// The read side of `cli::run`'s dispatch: the commands that never
/// append a studio event — `status`, `records` and `studio new
/// --dry-run` (D19, R24). `None` falls through to the append path.
pub fn read(common: &Common, cmd: &Cmd, env: &Env, base: &Path) -> Option<Result<String, Fail>> {
    match cmd {
        Cmd::Status {
            json,
            all: true,
            full,
        } => Some(status_all(env, base, *json, *full)),
        Cmd::Status { json, full, .. } => Some(status(common, env, base, *json, *full)),
        Cmd::Records { json, all, kind } => {
            Some(records(common, env, base, *json, *all, kind.as_deref()))
        }
        Cmd::Metrics { json, all, since } => Some(crate::metrics_cli::metrics(
            common,
            env,
            base,
            *json,
            *all,
            since.as_deref(),
        )),
        Cmd::Digest { all, since, format } => Some(crate::metrics_cli::digest(
            common,
            env,
            base,
            *all,
            since.as_deref(),
            *format,
        )),
        Cmd::Scorecard { json } => Some(crate::scorecard_cli::scorecard(common, env, base, *json)),
        Cmd::CastSuggest { json } => Some(cast_suggest(common, env, base, *json)),
        // `studio cast show` only reads the ledger — the effective cast
        // as a cast file, or the same settings structured.
        Cmd::StudioCast(crate::args::CastCmd::Show { json }) => {
            Some(cast_show(common, env, base, *json))
        }
        Cmd::ReportShow { file } => {
            let mut out = std::io::stdout().lock();
            Some(report_show(common, env, base, file, &mut out).map(|()| String::new()))
        }
        Cmd::MsgShow { seq, json } => Some(crate::msg_show::show(common, env, base, *seq, *json)),
        Cmd::Design(crate::args::DesignCmd::Show {
            version,
            round,
            json,
        }) => Some(crate::verbs_design::design_show(
            common, env, base, *version, *round, *json,
        )),
        Cmd::StudioNew {
            dry_run: true,
            interactive: false,
            title,
            repo,
            cast_file,
            init,
            no_git,
            members,
            new_repos,
            ask,
            machine,
            ..
        } => Some(dry_run(
            common,
            env,
            base,
            &title.clone().unwrap_or_default(),
            &repo.clone().unwrap_or_default(),
            &cast_file.clone().unwrap_or_default(),
            (*init, *no_git, machine.as_deref()),
            members,
            new_repos,
            ask.as_ref(),
        )),
        _ => None,
    }
}

fn status_state(name: &str, mut state: StudioState, live: &crate::live::LiveView) -> StudioState {
    let progress = state.progress.clone();
    let progress_recent = state.progress_recent.clone();
    for (role, r) in state.roles.iter_mut() {
        if r.progress.is_none() {
            r.progress = progress.get(role).cloned();
        }
        r.recent_progress = progress_recent.get(role).cloned().unwrap_or_default();
        if live.work.get(&(name.to_string(), role.clone()))
            == Some(&backlot_model::summary::Work::Working)
        {
            r.running = live
                .running_cmds
                .get(&(name.to_string(), role.clone()))
                .cloned();
        }
    }
    state
}

/// `status [--studio <name>] [--json [--full]]` for one studio.
fn status(common: &Common, env: &Env, base: &Path, json: bool, full: bool) -> Result<String, Fail> {
    let name = crate::cli::studio_name(common, env)?;
    let resolved = crate::cli::resolve_base(env, common, base, &name)?;
    let dir = store::studio_dir(&resolved, &name);
    let state = store::load_state(&dir).map_err(store_fail)?;
    let now_ms = crate::live::now_ms();
    let mut live = crate::live::LiveView::read(&resolved, now_ms);
    if !json && live.accounts.is_empty() {
        let studio_names = store::studios(&resolved).unwrap_or_default();
        let mut all_states: Vec<(String, StudioState)> = studio_names
            .into_iter()
            .filter_map(|s| {
                let st = if s == name {
                    state.clone()
                } else {
                    store::load_state(&store::studio_dir(&resolved, &s)).ok()?
                };
                Some((s, st))
            })
            .collect();
        if !all_states.iter().any(|(s, _)| s == &name) {
            all_states.push((name.clone(), state.clone()));
        }
        let hstate = store::load_hstate(&store::hollywood_dir(&resolved)).unwrap_or_default();
        let cfg = config::hollywood(&env.vars).ok().flatten();
        live.accounts = crate::accounts_summary::derive_accounts_for_lot(
            &resolved,
            &env.vars,
            &all_states,
            &hstate,
            cfg.as_ref(),
            &live,
            now_ms,
        );
    }
    Ok(if json {
        let payload = status_state(&name, state, &live);
        let value = crate::status_json::slim(&payload, full);
        serde_json::to_string_pretty(&value).map_err(|e| Fail::refused(e.to_string()))?
    } else {
        render::status(
            &name,
            &state,
            &crate::signals::failed_roles(&dir, &state),
            now_ms,
            &live,
        )
    })
}

/// `records [--studio <name> | --all]`: `--studio` scopes to one;
/// plain and `--all` keep the every-studio read records has always
/// had.
fn records(
    common: &Common,
    env: &Env,
    base: &Path,
    json: bool,
    all: bool,
    kind: Option<&str>,
) -> Result<String, Fail> {
    let (studio, resolved) = match (all, &common.studio) {
        (false, Some(name)) => {
            let name = crate::cli::check_studio_name(name)?;
            let resolved = crate::cli::resolve_base(env, common, base, &name)?;
            (Some(name), resolved)
        }
        _ => (None, base.to_path_buf()),
    };
    records_on(&resolved, studio.as_deref(), json, all, kind)
}

/// The server/shared records read under one state base. `studio: None`
/// is the every-studio read; `all` additionally makes a pinned studio
/// contradictory and is refused rather than silently narrowed.
pub(crate) fn records_on(
    base: &Path,
    studio: Option<&str>,
    json: bool,
    all: bool,
    kind: Option<&str>,
) -> Result<String, Fail> {
    if all && studio.is_some() {
        return Err(Fail::usage("--all and --studio do not mix"));
    }
    let names = match studio {
        Some(name) => vec![crate::cli::check_studio_name(name)?],
        None => store::studios(base).map_err(|e| Fail::refused(e.to_string()))?,
    };
    let mut logs = studio_logs(base, &names)?;
    if all || studio.is_none() {
        logs.extend(archived_studio_logs(base)?);
    }
    let mut recs = backlot_model::records(&logs);
    // `--kind <task_kind>` keeps only that kind's rows (L3).
    if let Some(kind) = kind {
        recs.retain(|r| r.task_kind == kind);
    }
    Ok(if json {
        serde_json::to_string_pretty(&recs).map_err(|e| Fail::refused(e.to_string()))?
    } else if recs.is_empty()
        && let Some(kind) = kind
    {
        format!("no deliveries recorded for kind '{kind}'\n")
    } else {
        render::records(&recs)
    })
}

/// Every archived studio's log under `<base>/archive/`, keyed by its
/// archive directory name (`<id>-<stamp>`) so archived history stays
/// distinct from any re-created studio with the same id.
fn archived_studio_logs(base: &Path) -> Result<Vec<backlot_model::StudioLog>, Fail> {
    let archived = store::archived_studios(base).map_err(|e| Fail::refused(e.to_string()))?;
    let mut logs = Vec::new();
    for (name, dir) in archived {
        let (events, _) = store::load_events(&dir).map_err(|e| {
            let detail = match e {
                StoreError::Io(e) => e.to_string(),
                StoreError::Corrupt(c) => c.to_string(),
                _ => "unexpected error".to_string(),
            };
            Fail::refused(format!("studio '{name}': {detail}"))
        })?;
        logs.push(backlot_model::StudioLog {
            studio: name,
            events,
        });
    }
    Ok(logs)
}

/// Every named studio's log for the cross-studio reads — the same
/// loader `records` and `cast --suggest` share.
fn studio_logs(base: &Path, names: &[String]) -> Result<Vec<backlot_model::StudioLog>, Fail> {
    let mut logs = Vec::new();
    for name in names {
        let (events, _) = store::load_events(&store::studio_dir(base, name)).map_err(|e| {
            let detail = match e {
                StoreError::Io(e) => e.to_string(),
                StoreError::Corrupt(c) => c.to_string(),
                _ => "unexpected error".to_string(),
            };
            Fail::refused(format!("studio '{name}': {detail}"))
        })?;
        logs.push(backlot_model::StudioLog {
            studio: name.clone(),
            events,
        });
    }
    Ok(logs)
}

/// `studio cast show [--json]`: the effective cast — the fixed roles
/// as their newest recast has them, the rest as the newest
/// `studio.cast` or `studio.created` recorded. The plain form is a cast
/// file that `studio new --cast` reads back; `--json` is the same
/// settings structured. The read is `verbs::cast_show`, the same one the
/// server queue answers, so the two agree.
fn cast_show(common: &Common, env: &Env, base: &Path, json: bool) -> Result<String, Fail> {
    let name = crate::cli::studio_name(common, env)?;
    let base = crate::cli::resolve_base(env, common, base, &name)?;
    let res = crate::verbs::cast_show(&base, &name, json)?;
    Ok(if json {
        serde_json::to_string_pretty(&res.settings).map_err(|e| Fail::refused(e.to_string()))?
    } else {
        res.cast
    })
}

/// `cast --task <id> --suggest` (L3, D8): each declared candidate's
/// factual record for the task's kind across every studio's log —
/// counts and honest notices only, never a score or a pick.
fn cast_suggest(common: &Common, env: &Env, base: &Path, json: bool) -> Result<String, Fail> {
    let name = crate::cli::studio_name(common, env)?;
    let task = common
        .task
        .clone()
        .or_else(|| env.get("BACKLOT_TASK").map(String::from))
        .ok_or_else(|| Fail::usage("missing task: set BACKLOT_TASK or pass --task"))?;
    let base = crate::cli::resolve_base(env, common, base, &name)?;
    let dir = store::studio_dir(&base, &name);
    let state = store::load_state(&dir).map_err(store_fail)?;
    let t = state
        .tasks
        .get(&task)
        .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
    let candidates = state
        .studio
        .as_ref()
        .map(|s| s.candidates.as_slice())
        .unwrap_or(&[]);
    if candidates.is_empty() {
        return Err(Fail::refused(format!(
            "studio '{name}' declares no candidates"
        )));
    }
    let names = store::studios(&base).map_err(|e| Fail::refused(e.to_string()))?;
    let mut logs = studio_logs(&base, &names)?;
    logs.extend(archived_studio_logs(&base)?);
    let recs = backlot_model::records(&logs);
    let history = backlot_model::casting::candidate_history(candidates, &t.task_kind, &recs);
    Ok(if json {
        serde_json::to_string_pretty(&history).map_err(|e| Fail::refused(e.to_string()))?
    } else {
        render::cast_suggest(&task, &t.task_kind, &history)
    })
}

/// `report show --studio <s> --file <relpath>` (G3): streams one
/// studio artifact to `out`. Only `reports/…`, `checks/…`,
/// `messages/<file>`, `attention/<seq>.txt` and `requirements/v<n>.md`
/// (the on-disk `req/` directory — `req/v<n>.md` is accepted as the
/// same root) are served, the bytes are capped at 1 MiB, and the
/// resolved path must stay inside the studio directory — `..`,
/// absolute paths and symlinks that leave it are refused. `out` is a
/// parameter so the read can be captured in tests; production hands
/// it stdout.
pub(crate) fn report_show(
    common: &Common,
    env: &Env,
    base: &Path,
    file: &Path,
    out: &mut dyn std::io::Write,
) -> Result<(), Fail> {
    let name = crate::cli::studio_name(common, env)?;
    let resolved = crate::cli::resolve_base(env, common, base, &name)?;
    let bytes = report_show_bytes(&resolved, &name, file)?;
    out.write_all(&bytes)
        .map_err(|e| Fail::refused(e.to_string()))
}

/// The server/shared report read under one state base, returned as
/// UTF-8 text for the request wire. Valid UTF-8 files are byte-identical
/// to local stdout; invalid bytes use the same lossless-as-possible
/// replacement the other text viewers use.
pub(crate) fn report_show_on(base: &Path, studio: &str, file: &Path) -> Result<String, Fail> {
    let bytes = report_show_bytes(base, studio, file)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn report_show_bytes(base: &Path, studio: &str, file: &Path) -> Result<Vec<u8>, Fail> {
    const MAX_BYTES: u64 = 1024 * 1024;
    let name = crate::cli::check_studio_name(studio)?;
    let dir = store::studio_dir(base, &name);
    let rel = report_relpath(file)?;
    let root = dir
        .canonicalize()
        .map_err(|e| Fail::refused(e.to_string()))?;
    let real = dir
        .join(&rel)
        .canonicalize()
        .map_err(|_| Fail::refused(format!("no file '{}'", rel.display())))?;
    if !real.starts_with(&root) || !real.is_file() {
        return Err(Fail::refused(format!(
            "'{}' is outside studio '{name}'",
            rel.display()
        )));
    }
    let bytes = real
        .metadata()
        .map_err(|e| Fail::refused(e.to_string()))?
        .len();
    if bytes > MAX_BYTES {
        return Err(Fail::refused(format!(
            "'{}' is {} bytes — the report show limit is {} bytes",
            rel.display(),
            bytes,
            MAX_BYTES
        )));
    }
    std::fs::read(&real).map_err(|e| Fail::refused(e.to_string()))
}

/// The `--file` argument as a validated studio-relative path — the
/// same check `report_show` runs before touching the filesystem.
pub(crate) fn report_relpath(file: &Path) -> Result<std::path::PathBuf, Fail> {
    use std::path::Component;
    if file.is_absolute()
        || file.as_os_str().is_empty()
        || file.as_os_str().to_string_lossy().contains('\0')
    {
        return Err(Fail::refused(format!(
            "--file '{}' must be a studio-relative path",
            file.display()
        )));
    }
    let parts: Vec<String> = file
        .components()
        .map(|c| match c {
            Component::Normal(p) => Ok(p.to_string_lossy().into_owned()),
            _ => Err(Fail::refused(format!(
                "--file '{}' must not contain '..'",
                file.display()
            ))),
        })
        .collect::<Result<_, _>>()?;
    let Some(root) = parts.first() else {
        return Err(Fail::refused("--file names no folder"));
    };
    let tail_ok =
        |parts: &[String], want: fn(&str) -> bool| parts.len() == 2 && want(parts[1].as_str());
    let name = parts.last().map(String::as_str).unwrap_or_default();
    let ok = match root.as_str() {
        "reports" | "checks" => parts.len() >= 2,
        "messages" => parts.len() == 2,
        "attention" => tail_ok(&parts, |n| {
            n.strip_suffix(".txt")
                .is_some_and(|seq| !seq.is_empty() && seq.chars().all(|c| c.is_ascii_digit()))
        }),
        // `requirements/` is the G3 name for the ledger's `req/`.
        "requirements" | "req" => tail_ok(&parts, |n| {
            n.strip_suffix(".md").is_some_and(|stem| {
                let ver = stem
                    .split_once('-')
                    .map_or(stem, |(ver, slug)| if !slug.is_empty() { ver } else { "" });
                is_v_digits(ver)
            })
        }),
        "design" => {
            parts[1..].iter().all(|p| !p.starts_with('.'))
                && match parts.as_slice() {
                    [_, file] => file.strip_suffix(".md").is_some_and(|stem| {
                        let ver = stem.strip_suffix("-final").unwrap_or(stem);
                        is_v_digits(ver)
                    }),
                    [_, ver_dir, file] => {
                        is_v_digits(ver_dir)
                            && file.starts_with('r')
                            && file.strip_suffix(".md").is_some_and(|s| !s.is_empty())
                    }
                    _ => false,
                }
        }
        "plan" => {
            parts.len() >= 2
                && parts[1..].iter().all(|p| !p.starts_with('.'))
                && name.strip_suffix(".md").is_some_and(|s| !s.is_empty())
        }
        "decisions" => parts.as_slice() == ["decisions", "current.md"],
        _ => false,
    };
    if !ok {
        return Err(Fail::refused(format!(
            "--file '{name}' is not under reports/, checks/, messages/, attention/, requirements/, design/, plan/ or decisions/current.md"
        )));
    }
    let mut rel = std::path::PathBuf::from(root.as_str());
    if root == "requirements" {
        rel = std::path::PathBuf::from("req");
    }
    for part in &parts[1..] {
        rel.push(part);
    }
    Ok(rel)
}

fn is_v_digits(s: &str) -> bool {
    s.strip_prefix('v')
        .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
}

/// `studio new --dry-run`: every `studio new` check plus the draft's
/// own (D19) — nothing recorded, nothing created. A `--ask`/`--ask-file`
/// is checked non-empty and restated in the plan, but not queued.
#[expect(
    clippy::too_many_arguments,
    reason = "flags plus member/new-repo specs"
)]
fn dry_run(
    common: &Common,
    env: &Env,
    base: &Path,
    title: &str,
    repo: &str,
    cast_file: &Path,
    flags: (bool, bool, Option<&str>),
    members: &[backlot_model::members::MemberSpec],
    new_repos: &[backlot_model::members::NewRepoSpec],
    ask: Option<&crate::args::TextSource>,
) -> Result<String, Fail> {
    let name = crate::cli::studio_name(common, env)?;
    let (repo, members_plan) = if !members.is_empty() || !new_repos.is_empty() {
        let members = crate::members::canonicalize_members(members)?;
        let plan = crate::draft::check_plan(base, &name, &members, new_repos, cast_file, env)?;
        let ws = crate::members::workspace_dir(base, &name)
            .to_string_lossy()
            .into_owned();
        (ws, plan)
    } else {
        let repo = crate::args_studio::canonical_repo(repo);
        crate::draft::check_studio_slot(base, &name, flags.2.is_some())?;
        if let Some(machine) = flags.2 {
            crate::machine_backlot::preflight_studio_new(common, env, base, machine, false)?;
        }
        crate::draft::check_for_machine(
            base,
            &name,
            &repo,
            cast_file,
            env,
            flags.0,
            flags.1,
            flags.2.is_some(),
        )?;
        (repo, Vec::new())
    };
    let mut first_message = None;
    if let Some(ask) = ask {
        // The dry run precedes `materialize`, so `--ask`'s text is
        // still inline here; `--ask-file` names a file.
        let body = match ask {
            crate::args::TextSource::Text(text) => text.clone(),
            crate::args::TextSource::File(path) => std::fs::read_to_string(path)
                .map_err(|e| Fail::refused(format!("--ask-file {}: {e}", path.display())))?,
            crate::args::TextSource::Stdin => String::new(),
        };
        if body.trim().is_empty() {
            return Err(Fail::refused("the ask is empty"));
        }
        first_message = Some(crate::studio_fmt::first_message_line(&body));
    }
    Ok(crate::studio_fmt::studio_new(
        &backlot_model::req_results::StudioNewResult {
            studio: name,
            title: title.to_string(),
            repo,
            dry_run: true,
            members_plan,
            seq: None,
            ask_seq: None,
            first_message,
            notes: crate::draft::dry_run_notes(cast_file)?,
        },
    ))
}

/// `card list` — every card Hollywood has proposed, open first.
pub fn card_list(common: &Common, env: &Env) -> Result<String, Fail> {
    let base = base_of(common, env)?;
    let hdir = store::hollywood_dir(&base);
    let hstate = store::load_hstate(&hdir).map_err(store_fail)?;
    let cfg = config::hollywood(&env.vars);
    let roles = hrender::card_roles(&hstate, &hdir);
    Ok(hrender::hollywood_block(&hstate, &cfg, &roles))
}

/// `card show <id>` — one card's full read (D19): the header line,
/// then a `studio-new` card's draft — the cast's roles, candidates
/// and limits rendered, and the brief's lines. The TUI's "Show me"
/// view is this output.
pub fn card_show(common: &Common, env: &Env, id: u64) -> Result<String, Fail> {
    let base = base_of(common, env)?;
    let res = crate::verbs_hwood::card_show(&base, env, id)?;
    Ok(crate::verbs_hwood::format_card_show(&res))
}

/// `status --all`: every studio, one block each, then Hollywood's
/// cards and headline — the shape the expanded layer will draw (D16).
pub fn status_all(env: &Env, base: &Path, json: bool, full: bool) -> Result<String, Fail> {
    let names = store::studios(base).map_err(|e| Fail::refused(e.to_string()))?;
    // One clock for the read and the render, so the age check and the
    // `next:` ages agree.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let live = crate::live::LiveView::read(base, now_ms);
    let mut loaded = Vec::with_capacity(names.len());
    for name in &names {
        let dir = store::studio_dir(base, name);
        let state = store::load_state(&dir).map_err(store_fail)?;
        loaded.push((name.clone(), dir, state));
    }
    let hstate = store::load_hstate(&store::hollywood_dir(base)).map_err(store_fail)?;
    let cfg = config::hollywood(&env.vars);
    let accounts = if !live.accounts.is_empty() {
        live.accounts.clone()
    } else {
        let studios_only: Vec<(String, StudioState)> = loaded
            .iter()
            .map(|(n, _, s)| (n.clone(), s.clone()))
            .collect();
        crate::accounts_summary::derive_accounts_for_lot(
            base,
            &env.vars,
            &studios_only,
            &hstate,
            cfg.as_ref().ok().and_then(|c| c.as_ref()),
            &live,
            now_ms,
        )
    };
    if json {
        let mut states = BTreeMap::new();
        for (name, _, state) in loaded {
            let payload = status_state(&name, state, &live);
            states.insert(name, crate::status_json::slim(&payload, full));
        }
        let j = serde_json::json!({
            "studios": states,
            "hollywood": hrender::hollywood_json(&hstate, &cfg),
            "accounts": accounts,
        });
        serde_json::to_string_pretty(&j).map_err(|e| Fail::refused(e.to_string()))
    } else {
        let mut render_live = live.clone();
        render_live.accounts = accounts.clone();
        let mut blocks = Vec::new();
        for (name, dir, state) in &loaded {
            blocks.push(render::status(
                name,
                state,
                &crate::signals::failed_roles(dir, state),
                now_ms,
                &render_live,
            ));
        }
        blocks.push(hrender::hollywood_block(
            &hstate,
            &cfg,
            &std::collections::BTreeMap::new(),
        ));
        let accts_block = crate::hrender_accounts::accounts_block(&accounts, now_ms);
        if !accts_block.is_empty() {
            blocks.push(accts_block);
        }
        Ok(blocks.join("\n"))
    }
}
