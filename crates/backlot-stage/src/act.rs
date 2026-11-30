//! Carrying out one reconcile action against the core and the ledger.
//! Ledger appends land before their terminal calls so a crash leaves
//! a recoverable state: a `role.closed` written first can never be
//! mistaken for a loss, and a `role.started` written last leaves a
//! live terminal to adopt.

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::EventBy;
use backlot_model::event::{ActorIdentity, Event, EventKind, NewEvent, RECOVERED, RESTARTED};
use backlot_model::state::StudioState;
use hc_proto::client::CallError;
use hc_proto::terminal::RunParams;

use crate::cli::Fail;
use crate::config;
use crate::daemon::Stage;
use crate::discover;
use crate::prompts;
use crate::reasons;
use crate::reconcile::{Action, RoleKind, Start};
use crate::runners::{self, LaunchCtx, StartDecision};
use crate::store::{self, StoreError};
use crate::workareas::{self, AreaFail};

/// The launch's per-session hook files (S9f): write the settings
/// file and truncate the signals file — a fresh session starts an
/// empty stream so a dead turn's last signal cannot read as its own.
pub(crate) fn prepare_hooks(hooks: &runners::HookSetup) -> std::io::Result<()> {
    prepare_hooks_with(&crate::driver::LocalDriver::new(), hooks)
}

/// [`prepare_hooks`] through a [`MachineDriver`], so both files land on
/// the machine the role runs on.
pub(crate) fn prepare_hooks_with(
    driver: &dyn crate::driver::MachineDriver,
    hooks: &runners::HookSetup,
) -> std::io::Result<()> {
    if let Some(parent) = hooks.settings.parent() {
        driver.create_dir_all(parent)?;
    }
    driver.write_file(&hooks.settings, hooks.content.as_bytes())?;
    driver.write_file(&hooks.signals, b"")?;
    Ok(())
}

/// A ledger event the stage appends for one studio. If the studio was
/// archived concurrently (`events.jsonl` gone), refuse without
/// re-creating the directory.
pub(crate) fn record(dir: &Path, kind: EventKind) -> Result<Event, Fail> {
    if !dir.join("events.jsonl").is_file() {
        return Err(Fail::refused("studio archived"));
    }
    store::append(dir, move |_state, _seq| {
        Ok::<_, std::convert::Infallible>(store::Pending {
            event: NewEvent::new(EventBy::role("stage"), kind),
            files: Vec::new(),
        })
    })
    .map_err(|e| match e {
        StoreError::Io(e) => Fail::refused(format!("append: {e}")),
        StoreError::Corrupt(c) => Fail::refused(format!("{c}")),
        StoreError::Refused(r) => Fail::refused(format!("{r}")),
        StoreError::Build(_) => unreachable!("the build closure cannot fail"),
    })
}

/// Call answers that mean the wire is gone — an `Rpc` answer is the
/// method's own verdict (usually "no such terminal"), tolerated.
/// Everything else goes through [`Fail::call`]: only a dead wire is
/// stage-fatal.
pub(crate) fn fatal(e: CallError) -> Fail {
    Fail::call(e)
}

/// A call result where an `Rpc` verdict is fine — anything else fails.
fn tolerate(r: Result<serde_json::Value, CallError>) -> Result<(), Fail> {
    match r {
        Err(e) if !matches!(e, CallError::Rpc(_)) => Err(fatal(e)),
        _ => Ok(()),
    }
}

/// The identity a ledger role key maps to: studio role configuration
/// or the cast the `actor-<task>-c<n>` key names (used by `Adopt`,
/// where `Start`'s own `actor` is unavailable). A fixed role answers
/// its newest recast; an actor answers its current cast, which a recast
/// of the actor key rewrote in the ledger.
fn desired_actor<'s>(state: &'s StudioState, role: &str) -> Option<&'s ActorIdentity> {
    if backlot_model::recast::is_fixed(role) {
        return state.fixed_identity(role);
    }
    let (task, n) = role.strip_prefix("actor-")?.rsplit_once("-c")?;
    let n: usize = n.parse().ok()?;
    state
        .tasks
        .get(task)?
        .casts
        .get(n.checked_sub(1)?)
        .map(|c| &c.actor)
}

/// A config file's text, empty when it does not exist — a read error
/// names the path only, never the contents.
fn read_config(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The env a role terminal gets: the adapter's, then the runner's own
/// config map, then the role's structural variables on top — the
/// launch's working set never overrides `BACKLOT_*`. `PATH` is the
/// one structural variable a config may bend: a configured value
/// replaces the inherited PATH (a runner installed under nvm, say)
/// but this exe's directory still leads, so `backlot` and the
/// shipped tools stay reachable. `BACKLOT_ROLE` is the ledger key —
/// `actor-<task>-c<n>` for an actor, never the bare kind name —
/// because it is what the role records under.
pub(crate) fn role_env(
    studio: &str,
    start: &Start,
    state_dir: &str,
    exe_dir: &str,
    path_env: &str,
    adapter_env: BTreeMap<String, String>,
    runner_env: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut env = adapter_env;
    let configured_path = runner_env.get("PATH").cloned();
    env.extend(runner_env);
    env.insert("BACKLOT_STUDIO".into(), studio.into());
    env.insert("BACKLOT_ROLE".into(), start.role.clone());
    env.insert(
        "BACKLOT_TERMINAL".into(),
        format!("bl-{studio}-{}", start.role),
    );
    if let Some(task) = &start.task {
        env.insert("BACKLOT_TASK".into(), task.clone());
    }
    env.insert("BACKLOT_STATE_DIR".into(), state_dir.into());
    let role_dir = crate::guard::studio_role_dir(state_dir, studio, &start.role);
    crate::guard::apply_env(
        &mut env,
        &role_dir,
        exe_dir,
        path_env,
        configured_path.as_deref(),
    );
    env
}

/// `true` when `reason` attention is already open for `role` — the
/// one-open-per-role-and-reason rule every raiser shares. Only an
/// explicit resolve closes attention; nothing here clears it.
pub(crate) fn attention_open(state: &StudioState, role: &str, reason: &str) -> bool {
    state
        .open_attention()
        .any(|a| a.role == role && a.reason == reason)
}

/// Clear any open work-area attention for `role` once `workareas::ensure`
/// succeeds on a later tick.
pub(crate) fn work_area_cleared_events(state: &StudioState, role: &str) -> Vec<EventKind> {
    state
        .open_attention()
        .filter(|a| {
            a.role == role
                && matches!(
                    a.reason.as_str(),
                    reasons::WORK_AREA_FAILED | reasons::NOT_A_GIT_REPO
                )
        })
        .map(|a| EventKind::AttentionCleared {
            target: a.seq,
            reason: Some("work area ready".into()),
        })
        .collect()
}

/// The lifecycle event a successful `terminal.run` appends:
/// `role.resumed` with the start's reason — `reopened` for a held
/// person's reopen, `recovered` for a lost role, `restarted` for a
/// `role.restart` — its session the requested one, since post-launch
/// runners report no id on a resume — and `role.started` otherwise.
/// `start_reason` names a fresh start's own reason (`restarted` for a
/// `--fresh` restart); an ordinary fresh start has none.
pub(crate) fn start_event(
    start: &Start,
    launch: &runners::Launch,
    address: &str,
    start_reason: Option<&'static str>,
    prompt_hash: Option<String>,
) -> EventKind {
    match &start.resume {
        Some(resume) => EventKind::RoleResumed {
            role: start.role.clone(),
            terminal: Some(address.into()),
            actor: Some(start.actor.clone()),
            session_id: Some(resume.session.clone()),
            reason: Some(resume.reason.into()),
            prompt_hash,
        },
        None => EventKind::RoleStarted {
            role: start.role.clone(),
            terminal: Some(address.into()),
            actor: Some(start.actor.clone()),
            session_id: launch.session_id(),
            reason: start_reason.map(String::from),
            prompt_hash,
        },
    }
}

/// The resume's `prompt changed` notice: the file under `messages/`
/// that carries it, and its body. The body names the absolute path a
/// fresh start would point the role at — the rendered `<role>.md`, or
/// `devin`'s `prompts/<role>.first.txt`, written now so the path
/// exists.
fn prompt_notice_body(
    dir: &Path,
    start: &Start,
    prompt_file: &Path,
) -> Result<(String, String), Fail> {
    let target = if start.actor.runner == "devin" {
        let line = prompts::first_line(prompt_file);
        prompts::first_file(dir, &start.role, &line)
            .map_err(|e| Fail::refused(format!("prompt: {e}")))?
    } else {
        prompt_file.to_path_buf()
    };
    let body = format!(
        "Your role prompt was updated (backlot {}). Read {} now and follow it from here on; your work so far and the studio's records still stand.\n",
        env!("CARGO_PKG_VERSION"),
        target.display()
    );
    Ok((format!("messages/prompt-{}.md", start.role), body))
}

/// Record `role.resumed` and, when one is owed, its `prompt changed`
/// notice in one append: a crash can never record the new hash without
/// the notice it owed, nor queue the notice without the hash that keeps
/// it from repeating.
fn record_resume(
    dir: &Path,
    kind: EventKind,
    role: &str,
    notice: Option<(String, String)>,
) -> Result<(), Fail> {
    if !dir.join("events.jsonl").is_file() {
        return Err(Fail::refused("studio archived"));
    }
    let queued = match notice {
        Some((dest, body)) => {
            let path = dir.join(&dest);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| Fail::refused(format!("notice file: {e}")))?;
            }
            std::fs::write(&path, body).map_err(|e| Fail::refused(format!("notice file: {e}")))?;
            Some(EventKind::MessageQueued {
                to: role.to_string(),
                file: Some(dest),
                purpose: Some("prompt".into()),
                source_seq: None,
                about: None,
            })
        }
        None => None,
    };
    let events = std::iter::once(kind).chain(queued);
    store::append_many(dir, move |_state, _seq| {
        Ok::<_, std::convert::Infallible>(
            events
                .map(|kind| store::Pending {
                    event: NewEvent::new(EventBy::role("stage"), kind),
                    files: Vec::new(),
                })
                .collect::<Vec<_>>(),
        )
    })
    .map_err(|e| match e {
        StoreError::Io(e) => Fail::refused(format!("append: {e}")),
        StoreError::Corrupt(c) => Fail::refused(format!("{c}")),
        StoreError::Refused(r) => Fail::refused(format!("{r}")),
        StoreError::Build(_) => unreachable!("the build closure cannot fail"),
    })?;
    Ok(())
}

struct LaunchCall<'a> {
    studio: &'a str,
    dir: &'a Path,
    state: &'a StudioState,
    start: &'a Start,
    launch: &'a runners::Launch,
    runner_env: BTreeMap<String, String>,
    prompt_hash: Option<String>,
    /// The work area `ensure` just produced — a hub path for a hub
    /// studio, the machine base's role dir for a machine studio.
    cwd: &'a str,
    /// The prompt-changed notice a resume owes — the file under
    /// `messages/` and its body — recorded in the same append as
    /// `role.resumed`, so a crash cannot record one without the other.
    prompt_notice: Option<(String, String)>,
}

/// The labels a role terminal carries (design.md "Role terminals").
/// Since U2 a role lives in its own studio's space under the
/// person's name — an actor's tab carries its task (`actor-b t2`).
pub(crate) fn labels(studio: &str, state: &StudioState, start: &Start) -> BTreeMap<String, String> {
    let tab = role_tab(state, &start.role, start.task.as_deref());
    let mut labels = BTreeMap::from([
        ("backlot.studio".to_string(), studio.to_string()),
        ("backlot.role".to_string(), start.role.clone()),
        ("herdr.space".to_string(), studio.to_string()),
        ("herdr.tab".to_string(), tab),
        ("herdr.seen".to_string(), "0".to_string()),
    ]);
    if let Some(task) = &start.task {
        labels.insert("backlot.task".to_string(), task.clone());
    }
    labels
}

/// The `herdr.tab` a role carries: the person's name — the
/// candidate's for an actor, the key for a fixed role — with the
/// actor's task after it (`actor-b t2`).
pub(crate) fn role_tab(state: &StudioState, role: &str, task: Option<&str>) -> String {
    let name = backlot_model::summary::role_name(state, role);
    match task {
        Some(task) => format!("{name} {task}"),
        None => name,
    }
}

impl Stage {
    /// The work area of a role in a machine studio (B4 slice 3): find the
    /// machine base once (recording `studio.worker`), make the clean clone
    /// of the bound repo there, then lay the worktrees under the base. Git
    /// runs on the machine through `machine.exec`. The returned string is
    /// the machine path a `terminal.run` cwd takes.
    async fn ensure_machine_area(
        &self,
        dir: &Path,
        state: &StudioState,
        studio: &str,
        machine: &str,
        start: &Start,
        area: &workareas::Area,
    ) -> Result<Result<String, AreaFail>, Fail> {
        // A no-git studio has no work areas and shares its bound path
        // between every role, exactly like a hub studio; it needs neither
        // the machine base nor a clone.
        if start.no_git {
            return Ok(Ok(start.repo.clone()));
        }
        // The base: the recorded `worker_dir`, or one `machine.exec` that
        // finds the machine's state dir. A replay reads the recorded path
        // and never calls the machine again.
        let base = match state.studio.as_ref().and_then(|s| s.worker_dir.clone()) {
            Some(base) => base,
            None => {
                // One blocking `machine.exec` finds the state dir; run it
                // off the current-thread runtime so the core's pump can
                // deliver the reply.
                let exec = self.exec_bridge.clone();
                let machine_name = machine.to_string();
                let found = tokio::task::spawn_blocking(move || {
                    crate::remote_git::exec_line(
                        &exec,
                        &machine_name,
                        workareas::state_dir_sh(),
                        crate::remote_git::git_timeout_secs(),
                    )
                })
                .await
                .map_err(|e| Fail::refused(format!("machine exec task: {e}")))?;
                let state_dir = match found {
                    Ok(out) if out.code == 0 => out.stdout,
                    Ok(out) => return Ok(Err(AreaFail::Git(workareas::err_line(&out)))),
                    Err(e) => return Ok(Err(AreaFail::Git(e.line()))),
                };
                let base = match workareas::machine_base_from(&state_dir, studio) {
                    Ok(base) => base,
                    Err(fail) => return Ok(Err(fail)),
                };
                record(dir, EventKind::StudioWorker { path: base.clone() })?;
                base
            }
        };
        // Git runs on the machine through `machine.exec{on}`. The git seam
        // is synchronous but the stage's runtime is current-thread and the
        // core's pump runs on it, so a blocking remote git call must run on
        // a blocking thread — otherwise the pump could never deliver the
        // reply and the tick would deadlock.
        let machine_name = machine.to_string();
        let exec = self.exec_bridge.clone();
        let repo_in = start.repo.clone();
        let base_in = base.clone();
        let studio_in = studio.to_string();
        let area_in = area.clone();
        let no_git = start.no_git;
        let ensured = tokio::task::spawn_blocking(move || {
            let remote = crate::driver::HcRemoteDriver::with_exec(
                machine_name,
                crate::driver::shared_git(),
                exec,
            );
            let mut git = remote.owned_git();
            // The clean clone: a machine studio binds a clone the stage
            // makes from the given repo — a path on the machine or a git
            // URL — never the person's working checkout (decision 7).
            let repo = workareas::ensure_clone(&mut *git, &repo_in, &base_in)?;
            // The worktrees go under the machine base. A workspace on a
            // machine is a single clone, so `members` is empty here.
            workareas::ensure(
                &mut *git,
                &studio_in,
                &repo,
                &[],
                no_git,
                Path::new(&base_in),
                &area_in,
            )
        })
        .await
        .map_err(|e| Fail::refused(format!("machine git task: {e}")))?;
        Ok(ensured.map(|p| p.to_string_lossy().into_owned()))
    }

    /// `terminal.kill` then `terminal.rm`, tolerating a terminal that
    /// is already gone. `address` is the hc address (`t7`).
    pub(crate) async fn remove(&self, address: &str) -> Result<(), Fail> {
        let kill = self.driver.kill(&self.client, address).await;
        tolerate(kill.map(|t| serde_json::to_value(t).unwrap_or_default()))?;
        tolerate(self.driver.rm(&self.client, address).await)
    }

    /// `terminal.run` a role, then record `role.started` with its
    /// address. A method-level refusal (a name taken in a race, an
    /// argv the core rejects) raises `launch refused` attention —
    /// once per role and reason — reports `false` so the tick's
    /// real-launch slot is handed back, and the start is retried
    /// next tick. `true` is accepted; a dead wire is fatal.
    async fn launch(&self, call: LaunchCall<'_>) -> Result<bool, Fail> {
        let LaunchCall {
            studio,
            dir,
            state,
            start,
            launch,
            runner_env,
            prompt_hash,
            cwd,
            prompt_notice,
        } = call;
        // A runner's per-launch filesystem prep — cursor's
        // isolated tree — before anything starts. A failure is an
        // attention, not a half-configured role; the start retries
        // each tick. A healed open root gets one informational
        // attention: the detail names the path suffix only.
        match launch.prep.as_ref().map(runners::prepare) {
            Some(Err(detail)) => {
                let reason = launch
                    .prep
                    .as_ref()
                    .map(runners::prep_failed_reason)
                    .unwrap_or(reasons::CURSOR_PREP_FAILED);
                if !attention_open(state, &start.role, reason) {
                    record(
                        dir,
                        EventKind::AttentionRaised {
                            role: start.role.clone(),
                            reason: reason.into(),
                            detail,
                            needs_user: true,
                            account: None,
                            reset_at_ms: None,
                        },
                    )?;
                }
                return Ok(false);
            }
            Some(Ok(Some(runners::PrepNote::CursorDirOpen)))
                if !attention_open(state, &start.role, reasons::CURSOR_DIR_OPEN) =>
            {
                record(dir, runners::cursor::dir_open_event(&start.role))?;
            }
            Some(Ok(Some(runners::PrepNote::HooksUnavailable(rel)))) => {
                crate::stagelog::stage_log!(
                    "{}: hooks unavailable ({} is tracked)",
                    start.role,
                    rel
                );
                if !attention_open(state, &start.role, reasons::HOOKS_UNAVAILABLE) {
                    record(
                        dir,
                        EventKind::AttentionRaised {
                            role: start.role.clone(),
                            reason: reasons::HOOKS_UNAVAILABLE.into(),
                            detail: format!(
                                "{rel} is tracked in git; backlot left it untouched so existing evidence remains in use"
                            ),
                            needs_user: false,
                            account: None,
                            reset_at_ms: None,
                        },
                    )?;
                }
            }
            _ => {}
        }
        // S9f: the per-session hook files — settings rewritten,
        // signals truncated — at every start and resume, so a moved
        // binary or studio directory heals on the next launch.
        if let Some(hooks) = &launch.hooks {
            prepare_hooks_with(&*self.driver, hooks)
                .map_err(|e| Fail::refused(format!("hook files: {e}")))?;
        } else if let Some(sig) = launch.prep.as_ref().and_then(runners::prep_signals_file) {
            runners::truncate_signals_with(&*self.driver, sig)
                .map_err(|e| Fail::refused(format!("hook files: {e}")))?;
        }
        let role_dir = dir.join("roles").join(&start.role);
        crate::guard::prepare_role_with(&*self.driver, &role_dir, &self.exe_dir)
            .map_err(|e| Fail::refused(format!("guard files: {e}")))?;
        // The cwd is the work area `ensure` produced: a hub path for a
        // hub studio, the machine base's own role dir for a machine
        // studio (B4 slice 3). A studio with a machine launches on it:
        // `terminal.run{on}` and the answer's `host-b/t7`, which the
        // ledger records and every later call addresses.
        let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
        let remote;
        let driver: &dyn crate::driver::MachineDriver = match &machine {
            Some(name) => {
                remote = crate::driver::HcRemoteDriver::with_exec(
                    name.clone(),
                    self.git.clone(),
                    self.exec_bridge.clone(),
                );
                &remote
            }
            None => &*self.driver,
        };
        let run = driver
            .run(
                &self.client,
                RunParams {
                    argv: launch.argv.clone(),
                    name: Some(start.terminal.clone()),
                    cwd: Some(cwd.to_string()),
                    env: role_env(
                        studio,
                        start,
                        &self.state_dir,
                        &self.exe_dir,
                        &self.path_env,
                        launch.env.clone(),
                        runner_env,
                    ),
                    labels: labels(studio, state, start),
                    no_parent: true,
                    no_notify: true,
                    ..RunParams::default()
                },
            )
            .await;
        let address = match run {
            Ok(r) => r.terminal.address,
            Err(CallError::Rpc(e)) => {
                crate::stagelog::stage_log!("terminal.run {} refused: {e}", start.terminal);
                if !attention_open(state, &start.role, reasons::LAUNCH_REFUSED) {
                    record(
                        dir,
                        EventKind::AttentionRaised {
                            role: start.role.clone(),
                            reason: reasons::LAUNCH_REFUSED.into(),
                            detail: format!("terminal.run: {e}"),
                            needs_user: false,
                            account: None,
                            reset_at_ms: None,
                        },
                    )?;
                }
                return Ok(false);
            }
            Err(e) => return Err(fatal(e)),
        };
        let start_reason = state
            .roles
            .get(&start.role)
            .and_then(|r| r.restart.as_ref())
            .and_then(|r| r.fresh.then_some(RESTARTED));
        let kind = start_event(start, launch, &address, start_reason, prompt_hash);
        match kind {
            // A resume records its `role.resumed` and any owed `prompt
            // changed` notice together — both or neither.
            EventKind::RoleResumed { .. } => {
                record_resume(dir, kind, &start.role, prompt_notice)?;
            }
            _ => {
                record(dir, kind)?;
            }
        }
        crate::stagelog::stage_log!("started {} as {}", start.role, start.terminal);
        Ok(true)
    }

    /// The launch env a role gets for `runner`: `<state>/agent.env`
    /// and the `[env_file]`/`[runner_env]` layers of
    /// `<base>/config.toml`, then the user config's `[runner_env]` as
    /// a lower layer than the per-core one — `hollywood setup` writes
    /// its PATH there, and every role (Hollywood included) reads it
    /// through this one call. Values reach the terminal through
    /// `terminal.run` env only. Missing pieces are no extra env; a
    /// malformed one is the caller's `attention.raised` detail, so
    /// the role starts nothing.
    pub(crate) fn runner_env(&self, runner: &str) -> Result<BTreeMap<String, String>, String> {
        let state_dir = Path::new(&self.state_dir);
        let core_path = state_dir.join("config.toml");
        let core_text = read_config(&core_path)?;
        let host = self.effective_host_env();
        let user_path = config::config_path(&host);
        let user_text = read_config(&user_path)?;
        let home = host
            .get("HOME")
            .map(Path::new)
            .unwrap_or_else(|| Path::new("/"));
        config::runner_env_layered_home(state_dir, &core_text, &user_text, runner, home)
    }

    /// `<program> --version`'s first line, asked once per launch
    /// program per stage run — the program is `argv[0]`, which the
    /// runner name need not equal (`cursor` launches
    /// `cursor-agent`); a failure stays an empty `runner_version`.
    pub(crate) fn runner_version(&self, program: &str) -> Option<String> {
        if let Some(v) = self.versions.borrow().get(program) {
            return v.clone();
        }
        let v = discover::runner_version(&*self.exec, program);
        self.versions.borrow_mut().insert(program.into(), v.clone());
        v
    }

    /// One reconcile action. Ledger appends land before their terminal
    /// calls so a crash leaves a recoverable state. `real_slot_free`
    /// is the tick's one-real-launch allowance: a deferred start
    /// waits for the next tick. `blocked` is every `(runner, folder)`
    /// with a live post-launch role still missing its session id.
    pub(crate) async fn act(
        &self,
        studio: &str,
        dir: &Path,
        state: &StudioState,
        action: &Action,
        real_slot_free: &mut bool,
        blocked: &std::collections::BTreeSet<(String, String)>,
    ) -> Result<(), Fail> {
        match action {
            Action::Lost { role, reason } => {
                record(
                    dir,
                    EventKind::RoleLost {
                        role: role.clone(),
                        reason: Some(reason.clone()),
                    },
                )?;
                crate::stagelog::stage_log!("lost {role}: {reason}");
            }
            Action::Attention {
                role,
                reason,
                detail,
            } => {
                if !attention_open(state, role, reason) {
                    record(
                        dir,
                        EventKind::AttentionRaised {
                            role: role.clone(),
                            reason: reason.clone(),
                            detail: detail.clone(),
                            needs_user: false,
                            account: None,
                            reset_at_ms: None,
                        },
                    )?;
                }
            }
            Action::ClearAttention { target, reason } => {
                record(
                    dir,
                    EventKind::AttentionCleared {
                        target: *target,
                        reason: Some(reason.clone()),
                    },
                )?;
            }
            Action::Stop {
                role,
                address,
                close,
                reason,
                ..
            } => {
                if *close {
                    record(
                        dir,
                        EventKind::RoleClosed {
                            role: role.clone(),
                            reason: Some(reason.clone()),
                        },
                    )?;
                }
                crate::stagelog::stage_log!("stopping {role}");
                self.remove(address).await?;
            }
            Action::DropTerminal { terminal, address } => {
                crate::stagelog::stage_log!("dropping stray terminal {terminal} ({address})");
                self.remove(address).await?;
            }
            // The program is already gone — only the record is left.
            // A refusal (`live`: the kill landed late, `not_found`: it
            // is already gone) is a tolerated `Rpc` answer retried next
            // tick, so only a real removal prints and a dead wire stays
            // fatal. A core without `terminal.rm` keeps the record.
            Action::RemoveFinished { terminal, address } => {
                if self
                    .driver
                    .supports(&self.client, hc_proto::method::TERMINAL_RM)
                {
                    match self.driver.rm(&self.client, address).await {
                        Ok(_) => crate::stagelog::stage_log!(
                            "cleared finished terminal {terminal} ({address})"
                        ),
                        Err(CallError::Rpc(_)) => {}
                        Err(e) => return Err(fatal(e)),
                    }
                }
            }
            Action::Adopt {
                role,
                terminal,
                address,
            } => {
                let actor = desired_actor(state, role).cloned();
                record(
                    dir,
                    EventKind::RoleStarted {
                        role: role.clone(),
                        terminal: Some(address.clone()),
                        session_id: actor
                            .as_ref()
                            .and_then(|a| runners::session_id(a, terminal)),
                        actor,
                        reason: Some("adopted after restart".into()),
                        prompt_hash: None,
                    },
                )?;
                crate::stagelog::stage_log!("adopted {terminal} for {role}");
            }
            Action::Resumed {
                role,
                address,
                session,
            } => {
                record(
                    dir,
                    EventKind::RoleResumed {
                        role: role.clone(),
                        terminal: Some(address.clone()),
                        actor: desired_actor(state, role).cloned(),
                        session_id: Some(session.clone()),
                        reason: Some(RECOVERED.into()),
                        prompt_hash: None,
                    },
                )?;
                crate::stagelog::stage_log!("resumed {role} on live terminal {address}");
            }
            Action::Start(start) => {
                // The role's work area (D10): a pure plan over the
                // injected git runner. A failure raises the matching
                // attention once per role and reason and the start
                // retries on a later tick. A machine studio's work area
                // lives on the machine, under its base (B4 decision 1);
                // a hub studio's is exactly as before.
                let area = workareas::area_of(start);
                let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
                let ensured = match &machine {
                    Some(name) => {
                        self.ensure_machine_area(dir, state, studio, name, start, &area)
                            .await?
                    }
                    None => workareas::ensure(
                        &mut *self.driver.git(),
                        studio,
                        &start.repo,
                        &start.members,
                        start.no_git,
                        dir,
                        &area,
                    )
                    .map(|p| p.to_string_lossy().into_owned()),
                };
                let cwd = match ensured {
                    Ok(cwd) => {
                        for kind in work_area_cleared_events(state, &start.role) {
                            record(dir, kind)?;
                        }
                        cwd
                    }
                    Err(fail) => {
                        let (reason, detail) = match fail {
                            AreaFail::NotGit => (
                                reasons::NOT_A_GIT_REPO,
                                format!("{} is not a git work tree", start.repo),
                            ),
                            AreaFail::Git(detail) => (reasons::WORK_AREA_FAILED, detail),
                        };
                        if !attention_open(state, &start.role, reason) {
                            record(
                                dir,
                                EventKind::AttentionRaised {
                                    role: start.role.clone(),
                                    reason: reason.into(),
                                    detail,
                                    needs_user: false,
                                    account: None,
                                    reset_at_ms: None,
                                },
                            )?;
                        }
                        return Ok(());
                    }
                };
                // A fresh start renders the role's prompt file and
                // gets the one line pointing at it (a file path for
                // `devin`); a resume renders the same file but passes
                // no first prompt — the runner would ignore it. A
                // resume's render failure is not fatal: the terminal
                // was never asked to carry a prompt on a resume before,
                // so it resumes without a hash and is told next time.
                let (prompt, prompt_hash, prompt_file) = match &start.resume {
                    Some(_) => match prompts::prepare(dir, studio, start, state) {
                        Ok(file) => (None, prompts::file_sha256(&file), Some(file)),
                        Err(e) => {
                            crate::stagelog::stage_log!(
                                "{}: prompt render failed on resume: {e}",
                                start.role
                            );
                            (None, None, None)
                        }
                    },
                    None => {
                        let file = prompts::prepare(dir, studio, start, state)
                            .map_err(|e| Fail::refused(format!("prompt: {e}")))?;
                        let hash = prompts::file_sha256(&file);
                        let line = prompts::first_line(&file);
                        let cmd_prompt = if start.actor.runner == "devin" {
                            let f = prompts::first_file(dir, &start.role, &line)
                                .map_err(|e| Fail::refused(format!("prompt: {e}")))?;
                            Some(f.to_string_lossy().into_owned())
                        } else {
                            Some(line)
                        };
                        (cmd_prompt, hash, None)
                    }
                };
                // A resume whose rendered prompt differs from the last
                // recorded hash leaves the role working from old
                // instructions: it is owed one notice naming the new
                // file, delivered like any message (only when it is
                // idle). An unchanged hash sends nothing.
                let prompt_notice = match (&prompt_hash, prompt_file) {
                    (Some(hash), Some(file))
                        if start.resume.is_some()
                            && state
                                .roles
                                .get(&start.role)
                                .and_then(|r| r.prompt_hash.as_deref())
                                != Some(hash.as_str()) =>
                    {
                        Some(prompt_notice_body(dir, start, &file)?)
                    }
                    _ => None,
                };
                let studio_dir = dir.to_string_lossy();
                let ctx = LaunchCtx {
                    terminal: &start.terminal,
                    cwd: &cwd,
                    prompt: prompt.as_deref(),
                    resume: start.resume.as_ref().map(|r| r.session.as_str()),
                    studio_dir: &studio_dir,
                    stage_env: &self.env_vars,
                    role: &start.role,
                    checks: state
                        .studio
                        .as_ref()
                        .map(|s| s.checks.as_slice())
                        .unwrap_or(&[]),
                    answer_trust: self.stage_cfg.get().answer_trust,
                };
                if start.resume.is_some()
                    && matches!(start.kind, RoleKind::Director | RoleKind::Writer)
                {
                    let _ = crate::repo_note::sync_studio_snapshot(dir, &start.repo);
                }
                let grants: Vec<backlot_model::event::PermitRecord> =
                    backlot_model::permit::grants_for(
                        state,
                        &backlot_model::permit::role_key(state, &start.role),
                    )
                    .into_iter()
                    .cloned()
                    .collect();
                let planned = runners::plan(&start.actor, &ctx).map(|mut launch| {
                    runners::apply_permits(&mut launch, &start.actor.runner, &grants);
                    launch
                });
                match runners::decide_start(
                    planned,
                    &start.actor.runner,
                    self.runner_env(&start.actor.runner),
                    real_slot_free,
                    blocked,
                    &cwd,
                ) {
                    // A refusal is an `attention.raised`, not a
                    // launch — one open attention per role and
                    // reason, re-checked each tick.
                    StartDecision::Attention(e) => {
                        if !attention_open(state, &start.role, e.reason) {
                            record(
                                dir,
                                EventKind::AttentionRaised {
                                    role: start.role.clone(),
                                    reason: e.reason.into(),
                                    detail: e.detail,
                                    needs_user: false,
                                    account: None,
                                    reset_at_ms: None,
                                },
                            )?;
                        }
                    }
                    StartDecision::Defer => {}
                    StartDecision::Launch { launch, runner_env } => {
                        // `role.started` carries the runner's version
                        // when `--version` answered. A refused launch
                        // hands the tick's real-launch slot back so a
                        // stuck role cannot starve the ones behind it.
                        let mut start = start.clone();
                        start.actor.runner_version = launch
                            .argv
                            .first()
                            .and_then(|program| self.runner_version(program));
                        if !self
                            .launch(LaunchCall {
                                studio,
                                dir,
                                state,
                                start: &start,
                                launch: launch.as_ref(),
                                runner_env,
                                prompt_hash,
                                cwd: &cwd,
                                prompt_notice,
                            })
                            .await?
                        {
                            *real_slot_free = true;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
