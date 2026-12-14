//! Carrying out one reconcile action against the core and the ledger.
//! Ledger appends land before their terminal calls so a crash leaves
//! a recoverable state: a `role.closed` written first can never be
//! mistaken for a loss, and a `role.started` written last leaves a
//! live terminal to adopt.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use backlot_model::EventBy;
use backlot_model::event::{ActorIdentity, Event, EventKind, NewEvent, RECOVERED, RESTARTED};
use backlot_model::state::StudioState;
use hc_proto::client::CallError;
use hc_proto::terminal::RunParams;

use crate::cli::Fail;
use crate::config;
use crate::daemon::Stage;
use crate::discover;
use crate::launch_telemetry::{self, LaunchTelemetry};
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
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn role_env(
    studio: &str,
    start: &Start,
    state_dir: &str,
    exe_dir: &str,
    path_env: &str,
    adapter_env: BTreeMap<String, String>,
    runner_env: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    role_env_with_token(
        studio,
        start,
        state_dir,
        exe_dir,
        path_env,
        adapter_env,
        runner_env,
        None,
        None,
    )
}

/// Same as [`role_env_with_token`] for a machine studio (B4 slice 7): uses
/// `<machine base>/roles/<role>/bin` and the machine's own `PATH` instead of
/// hub `state_dir`/`exe_dir`/`path_env`, and sets `BACKLOT_MACHINE_BASE` so
/// `guard` reads `<machine base>/guard.json`.
pub(crate) fn role_env_machine(
    studio: &str,
    start: &Start,
    machine_base: Option<&str>,
    adapter_env: BTreeMap<String, String>,
    machine_env: BTreeMap<String, String>,
    token: Option<&str>,
    explicit_compact: Option<u32>,
) -> BTreeMap<String, String> {
    let signals_file = adapter_env.get("BACKLOT_SIGNALS_FILE").cloned();
    let mut env = adapter_env;
    let machine_path = machine_env.get("PATH").cloned();
    env.extend(machine_env);
    runners::apply_compaction_override(&mut env, &start.actor, explicit_compact);
    env.insert("BACKLOT_STUDIO".into(), studio.into());
    env.insert("BACKLOT_ROLE".into(), start.role.clone());
    env.insert(
        "BACKLOT_TERMINAL".into(),
        format!("bl-{studio}-{}", start.role),
    );
    if let Some(task) = &start.task {
        env.insert("BACKLOT_TASK".into(), task.clone());
    }
    if let Some(sf) = signals_file {
        env.insert("BACKLOT_SIGNALS_FILE".into(), sf);
    }
    if let Some(base) = machine_base {
        let base = base.trim_end_matches('/');
        env.insert("BACKLOT_MACHINE_BASE".into(), base.into());
        let role_dir = Path::new(base).join("roles").join(&start.role);
        let role_bin = role_dir.join("bin");
        let path = match machine_path.filter(|p| !p.is_empty()) {
            Some(p) => format!("{}:{p}", role_bin.display()),
            None => role_bin.display().to_string(),
        };
        env.insert("PATH".into(), path);
        crate::guard_prep::apply_hooks_path(&mut env, &role_dir);
    } else if let Some(p) = machine_path.filter(|p| !p.is_empty()) {
        env.insert("PATH".into(), p);
    }
    if let Some(token) = token {
        env.insert("BACKLOT_ROLE_TOKEN".into(), token.into());
    }
    env
}

/// [`role_env`] plus a machine role's `BACKLOT_ROLE_TOKEN` (B4 slice 5): the
/// per-launch token whose `sha256` derives the role's document pair. A hub
/// role passes `None` and gets no token — its path is unchanged, the local
/// `BACKLOT_STATE_DIR` append. The token never reaches the ledger, the
/// summary, a log line or a document; only the role's env carries it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn role_env_with_token(
    studio: &str,
    start: &Start,
    state_dir: &str,
    exe_dir: &str,
    path_env: &str,
    adapter_env: BTreeMap<String, String>,
    runner_env: BTreeMap<String, String>,
    token: Option<&str>,
    explicit_compact: Option<u32>,
) -> BTreeMap<String, String> {
    let signals_file = adapter_env.get("BACKLOT_SIGNALS_FILE").cloned();
    let mut env = adapter_env;
    let configured_path = runner_env.get("PATH").cloned();
    env.extend(runner_env);
    runners::apply_compaction_override(&mut env, &start.actor, explicit_compact);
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
    if let Some(sf) = signals_file {
        env.insert("BACKLOT_SIGNALS_FILE".into(), sf);
    }
    if let Some(token) = token {
        env.insert("BACKLOT_ROLE_TOKEN".into(), token.into());
    }
    let role_dir = crate::guard::studio_role_dir(state_dir, studio, &start.role);
    // Actors get the conventional rustup/cargo bin directory on PATH even
    // when the stage itself was started without it. The role shim still
    // leads, so plain `cargo` keeps the guard while the runner's existing
    // benign cargo permission rule can match. Fixed roles keep the old PATH.
    let mut actor_path_env = None;
    let mut actor_configured_path = None;
    if start.kind == RoleKind::Actor {
        let home = env
            .get("HOME")
            .cloned()
            .or_else(|| std::env::var("HOME").ok())
            .filter(|h| h.starts_with('/') && !h.contains(':'));
        if let Some(home) = home {
            env.entry("HOME".into()).or_insert_with(|| home.clone());
            if let Some(p) = configured_path.as_deref() {
                actor_configured_path = runners::cargo_pins::path_with_cargo_bin(p, &home);
            } else {
                actor_path_env = runners::cargo_pins::path_with_cargo_bin(path_env, &home);
            }
        }
    }
    crate::guard::apply_env(
        &mut env,
        &role_dir,
        exe_dir,
        actor_path_env.as_deref().unwrap_or(path_env),
        actor_configured_path
            .as_deref()
            .or(configured_path.as_deref()),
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

/// Clear events for open launch/resume/prep refusal attentions when `role`
/// starts or resumes.
pub(crate) fn launch_cleared_events(
    state: &StudioState,
    role: &str,
    clear_reason: &str,
) -> Vec<EventKind> {
    state
        .open_attention()
        .filter(|a| a.role == role && reasons::is_launch_refusal(&a.reason))
        .map(|a| EventKind::AttentionCleared {
            target: a.seq,
            reason: Some(clear_reason.into()),
        })
        .collect()
}

/// The attention detail a launch refused for want of a role token carries:
/// the refusal's own line (the token never exists to name). `// B4 slice 5`.
pub(crate) fn launch_token_refusal(e: &Fail) -> String {
    format!("role token: {}", e.message())
}

/// The `reason` a fresh `RoleStarted` carries: `Some("restarted")` whenever
/// the role still owes a `role.restart` (whether `--fresh` or a non-fresh
/// restart whose role had no `session_id` to resume), so `reduce` clears
/// `entry.restart` instead of looping.
pub(crate) fn start_reason_for(state: &StudioState, role: &str) -> Option<&'static str> {
    state
        .roles
        .get(role)
        .and_then(|r| r.restart.as_ref())
        .map(|_| RESTARTED)
}

/// The lifecycle event a successful `terminal.run` appends:
/// `role.resumed` with the start's reason — `reopened` for a held
/// person's reopen, `recovered` for a lost role, `restarted` for a
/// `role.restart` — its session the requested one, since post-launch
/// runners report no id on a resume — and `role.started` otherwise.
/// `start_reason` names a fresh start's own reason (`restarted` for a
/// `--fresh` restart); an ordinary fresh start has none. `telemetry`
/// carries the counts already known at launch; `conversation_db_bytes`
/// lands only on a resume.
pub(crate) fn start_event(
    start: &Start,
    launch: &runners::Launch,
    address: &str,
    start_reason: Option<&'static str>,
    prompt_hash: Option<String>,
    telemetry: LaunchTelemetry,
) -> EventKind {
    match &start.resume {
        Some(resume) => EventKind::RoleResumed {
            role: start.role.clone(),
            terminal: Some(address.into()),
            actor: Some(start.actor.clone()),
            session_id: Some(resume.session.clone()),
            reason: Some(resume.reason.into()),
            prompt_hash,
            prompt_bytes: telemetry.prompt_bytes,
            compact_tokens: telemetry.compact_tokens,
            conversation_db_bytes: telemetry.conversation_db_bytes,
        },
        None => EventKind::RoleStarted {
            role: start.role.clone(),
            terminal: Some(address.into()),
            actor: Some(start.actor.clone()),
            session_id: launch.session_id(),
            reason: start_reason.map(String::from),
            prompt_hash,
            prompt_bytes: telemetry.prompt_bytes,
            compact_tokens: telemetry.compact_tokens,
        },
    }
}

/// The counts a launch records (AD-73): the rendered prompt's byte
/// length, the effective compaction threshold the launch's final
/// environment applies (`None` for a runner without compaction
/// control), plus — on a hub resume — the resumed agy conversation
/// database's size under `home`. Every value is a count; a missing or
/// unsupported one stays `None` and never blocks the launch. A machine
/// role's database lives on its machine, so its resume records none.
pub(crate) fn launch_counts(
    start: &Start,
    prompt_bytes: Option<u64>,
    compact_tokens: Option<u32>,
    machine: bool,
    home: Option<&Path>,
) -> LaunchTelemetry {
    let conversation_db_bytes = if machine {
        None
    } else {
        start.resume.as_ref().and_then(|resume| {
            launch_telemetry::conversation_db_bytes(
                &start.actor.runner,
                home,
                Some(resume.session.as_str()),
            )
        })
    };
    LaunchTelemetry {
        prompt_bytes,
        compact_tokens,
        conversation_db_bytes,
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

/// The `prompt changed` notice body for a **machine** role: the target is
/// the machine path the prompt file lives at (readable on the machine),
/// so no hub file is touched (B4 slice 4).
fn machine_prompt_notice_body(start: &Start, prompt_file: &Path) -> (String, String) {
    let body = format!(
        "Your role prompt was updated (backlot {}). Read {} now and follow it from here on; your work so far and the studio's records still stand.\n",
        env!("CARGO_PKG_VERSION"),
        prompt_file.display()
    );
    (format!("messages/prompt-{}.md", start.role), body)
}

/// A rendered machine role's prompt: the first prompt (fresh start), the
/// text hash for the ledger, its byte length, and the file a resume's
/// notice names.
type MachinePrompt = (Option<String>, Option<String>, Option<u64>, Option<PathBuf>);

/// Render a machine role's prompt on the hub, mirror the studio files it
/// names, and write the prompt (and `devin`'s first-prompt file) to the
/// machine role dir (B4 slice 4). Returns `(first prompt, hash, bytes,
/// file)`: the first prompt for a fresh start, the text hash for the
/// ledger, its byte length, and the file the resume's notice names. This
/// runs on a blocking thread — its file calls block on the worker bridge.
#[allow(clippy::too_many_arguments)]
fn machine_prompt(
    machine: &str,
    base: &str,
    exec: crate::remote_git::ExecBridge,
    files: crate::remote_git::FileBridge,
    hub_dir: &Path,
    studio: &str,
    cwd: &str,
    start: &Start,
    state: &StudioState,
    resume: bool,
    devin: bool,
) -> Result<MachinePrompt, Fail> {
    let remote = crate::driver::HcRemoteDriver::with_bridges(
        machine,
        crate::driver::shared_git(),
        exec,
        files,
    );
    let mirror = crate::studio_mirror::StudioMirror::new(&remote, Path::new(base));
    let machine_role_dir = Path::new(base).join("roles").join(&start.role);
    let view = prompts::machine_view(hub_dir, cwd, &mirror.root_str(), start, state, None);
    let prepared = prompts::prepare_machine(
        &remote,
        &mirror,
        &machine_role_dir,
        studio,
        start,
        state,
        &view,
    );
    if resume {
        return match prepared {
            Ok((file, hash, bytes)) => {
                Ok((None, Some(hash), Some(bytes), Some(PathBuf::from(file))))
            }
            Err(e) if crate::remote_git::is_unavailable_io(&e) => {
                Err(Fail::unavailable(format!("prompt: {e}")))
            }
            Err(e) => {
                crate::stagelog::stage_log!("{}: prompt render failed on resume: {e}", start.role);
                Ok((None, None, None, None))
            }
        };
    }
    let (file, hash, bytes) = prepared.map_err(|e| map_launch_io("prompt", e))?;
    let line = prompts::first_line(Path::new(&file));
    let cmd_prompt = if devin {
        let f = prompts::first_file_machine(&remote, &machine_role_dir, &start.role, &line)
            .map_err(|e| Fail::refused(format!("prompt: {e}")))?;
        Some(f)
    } else {
        Some(line)
    };
    Ok((cmd_prompt, Some(hash), Some(bytes), None))
}

/// A hub role's rendered prompt at launch: the first prompt a fresh start
/// sends (`None` on a resume), the identity hash, the byte length the
/// launch records as `prompt_bytes`, and the file a resume's notice names.
#[derive(Default)]
pub(crate) struct HubPrompt {
    pub(crate) first: Option<String>,
    pub(crate) hash: Option<String>,
    pub(crate) bytes: Option<u64>,
    pub(crate) file: Option<PathBuf>,
}

/// The hub role's prompt at launch. A resume tolerates a render failure —
/// the terminal was never asked to carry a prompt on a resume — and keeps
/// every count `None`, so no telemetry claims a prompt it never rendered;
/// a fresh start refuses without one.
pub(crate) fn hub_prompt(
    dir: &Path,
    studio: &str,
    start: &Start,
    state: &StudioState,
) -> Result<HubPrompt, Fail> {
    if start.resume.is_some() {
        return Ok(match prompts::prepare_hashed(dir, studio, start, state) {
            Ok(p) => HubPrompt {
                first: None,
                hash: Some(p.hash),
                bytes: Some(p.bytes),
                file: Some(p.file),
            },
            Err(e) => {
                crate::stagelog::stage_log!("{}: prompt render failed on resume: {e}", start.role);
                HubPrompt::default()
            }
        });
    }
    let prepared = prompts::prepare_hashed(dir, studio, start, state)
        .map_err(|e| Fail::refused(format!("prompt: {e}")))?;
    let file = prepared.file;
    let line = prompts::first_line(&file);
    let first = if start.actor.runner == "devin" {
        let f = prompts::first_file(dir, &start.role, &line)
            .map_err(|e| Fail::refused(format!("prompt: {e}")))?;
        Some(f.to_string_lossy().into_owned())
    } else {
        Some(line)
    };
    Ok(HubPrompt {
        first,
        hash: Some(prepared.hash),
        bytes: Some(prepared.bytes),
        file: None,
    })
}

/// The role's pre-launch files through one driver: the runner's prep, its
/// hook settings (or a truncated signals file), and the guard shims. The
/// outer `Option` is the prep's note when a prep ran; the inner result is
/// that prep's own verdict. `backlot` overrides the shims' and hooks'
/// program (a machine role's), `None` uses `exe_dir/backlot`.
fn map_launch_io(label: &str, e: std::io::Error) -> Fail {
    if crate::remote_git::is_unavailable_io(&e) {
        Fail::unavailable(format!("{label}: {e}"))
    } else {
        Fail::refused(format!("{label}: {e}"))
    }
}

fn write_launch_files(
    driver: &dyn crate::driver::MachineDriver,
    prep: &Option<runners::Prep>,
    hooks: &Option<runners::HookSetup>,
    signals: Option<&Path>,
    role_dir: &Path,
    exe_dir: &str,
    backlot: Option<&str>,
) -> Result<Option<Result<Option<runners::PrepNote>, String>>, Fail> {
    let prep_result = prep
        .as_ref()
        .map(|p| runners::prepare_with(driver, p, backlot));
    if let Some(hooks) = hooks {
        prepare_hooks_with(driver, hooks).map_err(|e| map_launch_io("hook files", e))?;
    } else if let Some(sig) = signals {
        runners::truncate_signals_with(driver, sig).map_err(|e| map_launch_io("hook files", e))?;
    }
    match backlot {
        Some(bin) => crate::guard::prepare_role_bin(driver, role_dir, bin)
            .map_err(|e| map_launch_io("guard files", e))?,
        None => crate::guard::prepare_role_with(driver, role_dir, exe_dir)
            .map_err(|e| map_launch_io("guard files", e))?,
    }
    Ok(prep_result)
}

/// Record `role.started` or `role.resumed`, any owed `prompt changed` notice,
/// and clears for open launch-refusal attentions in one atomic append: a crash
/// cannot record a launch without clearing stale launch refusals or pair a new
/// hash without the notice it owed.
fn record_start(
    dir: &Path,
    kind: EventKind,
    role: &str,
    notice: Option<(String, String)>,
) -> Result<(), Fail> {
    if !dir.join("events.jsonl").is_file() {
        return Err(Fail::refused("studio archived"));
    }
    let clear_reason = match &kind {
        EventKind::RoleResumed { .. } => "role resumed",
        _ => "role started",
    };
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
                for_role: None,
                prompt: None,
            })
        }
        None => None,
    };
    let role = role.to_string();
    store::append_many(dir, move |live_state, _seq| {
        let clears = launch_cleared_events(live_state, &role, clear_reason);
        Ok::<_, std::convert::Infallible>(
            std::iter::once(kind)
                .chain(queued)
                .chain(clears)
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
    /// The rendered prompt's byte length, for `prompt_bytes`.
    prompt_bytes: Option<u64>,
    /// The threshold `compact_tokens_for` resolves for this launch; the
    /// final environment may still override it, so `launch` re-reads the
    /// effective value for `compact_tokens`.
    compact_tokens: u32,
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
    /// Enforce the hub↔machine `backlot --version` handshake before any
    /// role launches on `machine` (B4 slice 8). Returns `true` when launches
    /// may proceed (`Match`), `false` when the machine's binary is missing,
    /// mismatches (`Missing`/`Mismatch`), or is unreachable (`Unreachable`,
    /// which marks the machine down and pauses cleanly).
    pub(crate) async fn ensure_machine_handshake_at(
        &self,
        dir: &Path,
        state: &StudioState,
        machine: &str,
        now_ms: u64,
    ) -> Result<bool, Fail> {
        use crate::machine_backlot::{
            CachedHandshake, Handshake, format_mismatch_line, handshake, read_install_stamp,
        };

        let stamp = read_install_stamp(&self.base, machine);
        let cached = self
            .machine_handshakes
            .borrow()
            .get(machine)
            .filter(|c| c.stamp == stamp)
            .map(|c| c.outcome.clone());

        let outcome = match cached {
            Some(outcome) => outcome,
            None => {
                let expected = crate::version::version_text();
                let known_state_dir = self.machine_state_dirs.borrow().get(machine).cloned();
                let known_worker_dir = state.studio.as_ref().and_then(|s| s.worker_dir.as_deref());
                let (outcome, resolved_state_dir) = handshake(
                    &self.client,
                    machine,
                    &expected,
                    known_state_dir.as_deref(),
                    known_worker_dir,
                )
                .await?;
                if let Some(sd) = resolved_state_dir {
                    self.machine_state_dirs
                        .borrow_mut()
                        .insert(machine.to_string(), sd);
                }
                if !matches!(outcome, Handshake::Unreachable { .. }) {
                    self.machine_handshakes.borrow_mut().insert(
                        machine.to_string(),
                        CachedHandshake {
                            outcome: outcome.clone(),
                            stamp,
                        },
                    );
                }
                outcome
            }
        };

        // Reload the ledger here because `studio_pass` reuses one `&state`
        // snapshot across multiple `Action::Start`s in a single tick.
        let disk_state = store::load_state(dir).ok();
        let cur = disk_state.as_ref().unwrap_or(state);

        match &outcome {
            Handshake::Match { .. } => {
                self.mark_machine_up(Some(machine), now_ms);
                for a in cur
                    .open_attention()
                    .filter(|a| a.reason == reasons::MACHINE_BACKLOT_VERSION)
                {
                    record(
                        dir,
                        EventKind::AttentionCleared {
                            target: a.seq,
                            reason: Some("machine backlot matches".into()),
                        },
                    )?;
                }
                Ok(true)
            }
            Handshake::Missing { .. } | Handshake::Mismatch { .. } => {
                self.mark_machine_up(Some(machine), now_ms);
                if !cur
                    .open_attention()
                    .any(|a| a.reason == reasons::MACHINE_BACKLOT_VERSION)
                {
                    let detail = format_mismatch_line(machine, &outcome, false)
                        .unwrap_or_else(|| reasons::MACHINE_BACKLOT_VERSION.into());
                    record(
                        dir,
                        EventKind::AttentionRaised {
                            role: "stage".into(),
                            reason: reasons::MACHINE_BACKLOT_VERSION.into(),
                            detail,
                            needs_user: true,
                            account: None,
                            reset_at_ms: None,
                        },
                    )?;
                }
                Ok(false)
            }
            Handshake::Unreachable { .. } => {
                self.mark_machine_down(Some(machine), now_ms);
                Ok(false)
            }
        }
    }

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
        start: &Start,
        area: &workareas::Area,
        now_ms: u64,
    ) -> Result<Result<(String, Vec<String>), AreaFail>, Fail> {
        let Some(machine) = state.studio.as_ref().and_then(|s| s.machine.as_deref()) else {
            return Ok(Err(AreaFail::Git("missing machine".into())));
        };
        let base = match state.studio.as_ref().and_then(|s| s.worker_dir.clone()) {
            Some(base) => base,
            None => {
                let cached_state_dir = self.machine_state_dirs.borrow().get(machine).cloned();
                let state_dir = if let Some(state_dir) = cached_state_dir {
                    state_dir
                } else {
                    let unavail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let exec = self.tracked_exec_bridge(unavail.clone());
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
                    if unavail.load(std::sync::atomic::Ordering::Relaxed) {
                        self.mark_machine_down(Some(machine), now_ms);
                        return Err(Fail::unavailable(
                            "machine unreachable during state dir probe",
                        ));
                    }
                    match found {
                        Ok(out) if out.code == 0 => out.stdout,
                        Ok(out) => return Ok(Err(AreaFail::Git(workareas::err_line(&out)))),
                        Err(e) if e.is_unavailable() => {
                            self.mark_machine_down(Some(machine), now_ms);
                            return Err(Fail::unavailable(e.line()));
                        }
                        Err(e) => return Ok(Err(AreaFail::Git(e.line()))),
                    }
                };
                let base = match workareas::machine_base_from(&state_dir, studio) {
                    Ok(base) => base,
                    Err(fail) => return Ok(Err(fail)),
                };
                record(dir, EventKind::StudioWorker { path: base.clone() })?;
                base
            }
        };
        if start.no_git {
            return Ok(Ok((start.repo.clone(), Vec::new())));
        }
        let source = match workareas::resolve_clone_source(&start.repo) {
            Ok(source) => source,
            Err(fail) => return Ok(Err(fail)),
        };
        let machine_name = machine.to_string();
        let unavail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let exec = self.tracked_exec_bridge(unavail.clone());
        let base_in = base.clone();
        let studio_in = studio.to_string();
        let area_in = area.clone();
        let audit_in = match area {
            workareas::Area::Task(task_id) => workareas::audit_base_for_task(state, task_id),
            _ => None,
        };
        let no_git = start.no_git;
        let ensured = tokio::task::spawn_blocking(move || {
            let remote = crate::driver::HcRemoteDriver::with_exec(
                machine_name,
                crate::driver::shared_git(),
                exec,
            );
            let mut git = remote.owned_git();
            let repo = workareas::ensure_clone(&mut *git, &source, &base_in)?;
            workareas::ensure_with_audit(
                &mut *git,
                workareas::EnsureSpec {
                    studio: &studio_in,
                    repo: &repo,
                    members: &[],
                    no_git,
                    dir: Path::new(&base_in),
                    area: &area_in,
                    audit_base: audit_in.as_ref(),
                },
            )
        })
        .await
        .map_err(|e| Fail::refused(format!("machine git task: {e}")))?;
        if unavail.load(std::sync::atomic::Ordering::Relaxed) {
            self.mark_machine_down(Some(machine), now_ms);
            return Err(Fail::unavailable(
                "machine unreachable during work area setup",
            ));
        }
        Ok(ensured.map(|o| (o.path.to_string_lossy().into_owned(), o.fallbacks)))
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
    async fn launch(&self, call: LaunchCall<'_>, now_ms: u64) -> Result<bool, Fail> {
        let LaunchCall {
            studio,
            dir,
            state,
            start,
            launch,
            runner_env,
            prompt_hash,
            prompt_bytes,
            compact_tokens,
            cwd,
            prompt_notice,
        } = call;
        let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
        let base = state.studio.as_ref().and_then(|s| s.worker_dir.clone());
        let remote;
        let driver: &dyn crate::driver::MachineDriver = match &machine {
            Some(name) => {
                remote = crate::driver::HcRemoteDriver::with_bridges(
                    name.clone(),
                    self.git.clone(),
                    self.exec_bridge.clone(),
                    self.files_bridge.clone(),
                );
                &remote
            }
            None => &*self.driver,
        };
        let machine_backlot = base.as_deref().map(workareas::machine_bin_for_base);
        let role_dir = match (&machine, &base) {
            (Some(_), Some(base)) => Path::new(base).join("roles").join(&start.role),
            _ => dir.join("roles").join(&start.role),
        };
        let role_dir_in = role_dir.clone();
        let exe_dir = self.exe_dir.clone();
        let backlot_in = machine_backlot.clone();
        let prep_in = launch.prep.clone();
        let hooks_in = launch.hooks.clone();
        let signals_in = launch
            .prep
            .as_ref()
            .and_then(runners::prep_signals_file)
            .map(Path::to_path_buf);
        let machine_in = machine.clone();
        let prep_result = match machine_in {
            Some(name) => {
                let unavail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let exec_b = self.tracked_exec_bridge(unavail.clone());
                let files_b = self.tracked_file_bridge(unavail.clone());
                let written = tokio::task::spawn_blocking(move || {
                    let remote = crate::driver::HcRemoteDriver::with_bridges(
                        name,
                        crate::driver::shared_git(),
                        exec_b,
                        files_b,
                    );
                    write_launch_files(
                        &remote,
                        &prep_in,
                        &hooks_in,
                        signals_in.as_deref(),
                        &role_dir_in,
                        &exe_dir,
                        backlot_in.as_deref(),
                    )
                })
                .await
                .map_err(|e| Fail::refused(format!("machine files task: {e}")))?;
                if unavail.load(std::sync::atomic::Ordering::Relaxed)
                    || matches!(written, Err(Fail::Unavailable(_)))
                {
                    self.mark_machine_down(machine.as_deref(), now_ms);
                    return Ok(false);
                }
                written?
            }
            None => write_launch_files(
                &*self.driver,
                &prep_in,
                &hooks_in,
                signals_in.as_deref(),
                &role_dir,
                &self.exe_dir,
                None,
            )?,
        };
        // A runner's prep failure is an attention, not a half-configured
        // role; the start retries each tick.
        match prep_result {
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
        // A machine role gets a fresh token whose `sha256` derives its
        // document pair (`bl.r.<rid>` / `bl.a.<rid>`, B4 slice 5): the
        // stage issues it once per launch and keeps only `<rid>`. A hub
        // role gets none and keeps the local append path unchanged. A launch
        // with no OS randomness is refused (no weak token) through the same
        // attention path a refused launch uses.
        let (token, rid) = match &machine {
            Some(_) => {
                let mut docs = crate::role_docs::RoleDocs::load(dir);
                match docs.issue(studio, &start.role, &start.terminal, crate::live::now_ms()) {
                    Ok((rid, token)) => (Some(token), Some(rid)),
                    Err(e) => {
                        if !attention_open(state, &start.role, reasons::LAUNCH_REFUSED) {
                            record(
                                dir,
                                EventKind::AttentionRaised {
                                    role: start.role.clone(),
                                    reason: reasons::LAUNCH_REFUSED.into(),
                                    detail: launch_token_refusal(&e),
                                    needs_user: false,
                                    account: None,
                                    reset_at_ms: None,
                                },
                            )?;
                        }
                        return Ok(false);
                    }
                }
            }
            None => (None, None),
        };
        // Write the machine guard policy snapshot before `terminal.run` starts
        // the role, and resolve the machine's own PATH (never the hub's).
        let explicit_compact = state
            .studio
            .as_ref()
            .and_then(|s| backlot_model::compaction::explicit_for_role(&s.compaction, &start.role));
        let term_env = match &machine {
            Some(machine_name) => {
                self.sync_guard_snapshot_at(studio, dir, true, now_ms).await;
                if self.is_machine_down(Some(machine_name)) {
                    return Ok(false);
                }
                let mut machine_env = self
                    .machine_launch_env(machine_name, &start.actor.runner, now_ms)
                    .await;
                if self.is_machine_down(Some(machine_name)) {
                    return Ok(false);
                }
                if start.kind == RoleKind::Actor
                    && let Some(home) = machine_env.get("HOME").cloned()
                {
                    if let Some(cfg) = state.studio.as_ref() {
                        runners::cargo_pins::overlay_launch_env(
                            &mut machine_env,
                            &cfg.checks,
                            &home,
                        );
                    }
                    let path = machine_env.get("PATH").cloned().unwrap_or_default();
                    if let Some(path) = runners::cargo_pins::path_with_cargo_bin(&path, &home) {
                        machine_env.insert("PATH".into(), path);
                    }
                }
                role_env_machine(
                    studio,
                    start,
                    base.as_deref(),
                    launch.env.clone(),
                    machine_env,
                    token.as_deref(),
                    explicit_compact,
                )
            }
            None => role_env_with_token(
                studio,
                start,
                &self.state_dir,
                &self.exe_dir,
                &self.path_env,
                launch.env.clone(),
                runner_env,
                token.as_deref(),
                explicit_compact,
            ),
        };
        // The threshold this launch actually applies, read from the final
        // environment: `[runner_env.<runner>]` may have overwritten the
        // default, and an explicit `[compaction]` value wins over both.
        let compact_tokens =
            runners::effective_compact_tokens(&start.actor, compact_tokens, &term_env);
        let run = driver
            .run(
                &self.client,
                RunParams {
                    argv: launch.argv.clone(),
                    name: Some(start.terminal.clone()),
                    cwd: Some(cwd.to_string()),
                    env: term_env,
                    labels: labels(studio, state, start),
                    no_parent: true,
                    no_notify: true,
                    ..RunParams::default()
                },
            )
            .await;
        self.observe_machine_call(machine.as_deref(), &run, now_ms);
        let address = match run {
            Ok(r) => r.terminal.address,
            Err(ref err) if machine.is_some() && crate::driver::is_line_down_call_error(err) => {
                return Ok(false);
            }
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
        // Record the terminal address the launch answered, so a restarted
        // stage keeps recognising this role's documents (B4 slice 5).
        if let Some(rid) = &rid {
            crate::role_docs::RoleDocs::load(dir).set_address(rid, &address);
        }
        let start_reason = start_reason_for(state, &start.role);
        let telemetry = launch_counts(
            start,
            prompt_bytes,
            compact_tokens,
            machine.is_some(),
            self.env_vars.get("HOME").map(String::as_str).map(Path::new),
        );
        let kind = start_event(
            start,
            launch,
            &address,
            start_reason,
            prompt_hash,
            telemetry,
        );
        let notice = matches!(kind, EventKind::RoleResumed { .. })
            .then_some(prompt_notice)
            .flatten();
        record_start(dir, kind, &start.role, notice)?;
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
    #[cfg(test)]
    pub(crate) async fn act(
        &self,
        studio: &str,
        dir: &Path,
        state: &StudioState,
        action: &Action,
        real_slot_free: &mut bool,
        blocked: &std::collections::BTreeSet<(String, String)>,
    ) -> Result<(), Fail> {
        self.act_at(
            studio,
            dir,
            state,
            action,
            real_slot_free,
            blocked,
            crate::live::now_ms(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn act_at(
        &self,
        studio: &str,
        dir: &Path,
        state: &StudioState,
        action: &Action,
        real_slot_free: &mut bool,
        blocked: &std::collections::BTreeSet<(String, String)>,
        now_ms: u64,
    ) -> Result<(), Fail> {
        let studio_machine = state.studio.as_ref().and_then(|s| s.machine.as_deref());
        if self.is_machine_down(studio_machine) {
            return Ok(());
        }
        match action {
            Action::Lost { role, reason } => {
                // The turn's usage lands before the loss is recorded, so
                // `metrics` sees a count for the role even when the terminal
                // already vanished.
                self.flush_role_usage(studio, dir, state, role, now_ms);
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
            Action::Close { role, reason } => {
                self.flush_role_usage(studio, dir, state, role, now_ms);
                record(
                    dir,
                    EventKind::RoleClosed {
                        role: role.clone(),
                        reason: Some(reason.clone()),
                    },
                )?;
                let pair = (studio.to_string(), role.clone());
                self.usage_stop.borrow_mut().remove(&pair);
                self.role_cwd.borrow_mut().remove(&pair);
            }
            Action::Stop {
                role,
                address,
                close,
                reason,
                ..
            } => {
                // Capture the turn before the role leaves the ledger; a
                // readable-but-unsettled read gets one retry after the
                // terminal is removed, when a trailing line may have flushed.
                let settled = self.flush_role_usage(studio, dir, state, role, now_ms);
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
                if !settled {
                    self.flush_role_usage(studio, dir, state, role, now_ms);
                }
                let pair = (studio.to_string(), role.clone());
                self.usage_stop.borrow_mut().remove(&pair);
                self.role_cwd.borrow_mut().remove(&pair);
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
                        prompt_bytes: None,
                        compact_tokens: None,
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
                        prompt_bytes: None,
                        compact_tokens: None,
                        conversation_db_bytes: None,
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
                if let Some(name) = machine.as_deref()
                    && !self
                        .ensure_machine_handshake_at(dir, state, name, now_ms)
                        .await?
                {
                    return Ok(());
                }
                let ensured = match &machine {
                    Some(_) => {
                        match self
                            .ensure_machine_area(dir, state, studio, start, &area, now_ms)
                            .await
                        {
                            Ok(res) => res,
                            Err(Fail::Unavailable(_)) => return Ok(()),
                            Err(e) => return Err(e),
                        }
                    }
                    None => {
                        let audit_base = match &area {
                            workareas::Area::Task(task_id) => {
                                workareas::audit_base_for_task(state, task_id)
                            }
                            _ => None,
                        };
                        workareas::ensure_with_audit(
                            &mut *self.driver.git(),
                            workareas::EnsureSpec {
                                studio,
                                repo: &start.repo,
                                members: &start.members,
                                no_git: start.no_git,
                                dir,
                                area: &area,
                                audit_base: audit_base.as_ref(),
                            },
                        )
                        .map(|o| (o.path.to_string_lossy().into_owned(), o.fallbacks))
                    }
                };
                let cwd = match ensured {
                    Ok((cwd, fallbacks)) => {
                        for kind in work_area_cleared_events(state, &start.role) {
                            record(dir, kind)?;
                        }
                        if !fallbacks.is_empty()
                            && let workareas::Area::Task(task_id) = &area
                            && let Some(t) = state.tasks.get(task_id)
                            && t.audit_for.is_some()
                        {
                            crate::supervisor_review::record_audit_fallback(
                                dir,
                                &t.acceptance,
                                &fallbacks,
                            );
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
                // Reload state when a machine area probe may have recorded
                // `StudioWorker` so prompt mirroring, role shims and `guard.json`
                // see `worker_dir` on the very first launch.
                let fresh_state = state
                    .studio
                    .as_ref()
                    .is_some_and(|s| s.machine.is_some() && s.worker_dir.is_none())
                    .then(|| store::load_state(dir).ok())
                    .flatten();
                let state = fresh_state.as_ref().unwrap_or(state);
                // A machine studio's role dir lives on the machine, under
                // its base (B4 slice 4): `<base>/roles/<role>/`. Its
                // prompt, hooks, shims and signals all land there, and the
                // prompt's studio files are mirrored so the role can read
                // them. A hub role's paths are exactly as before.
                let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
                let base = state.studio.as_ref().and_then(|s| s.worker_dir.clone());
                // A fresh start renders the role's prompt file and
                // gets the one line pointing at it (a file path for
                // `devin`); a resume renders the same file but passes
                // no first prompt — the runner would ignore it. A
                // resume's render failure is not fatal: the terminal
                // was never asked to carry a prompt on a resume before,
                // so it resumes without a hash and is told next time.
                //
                // A machine role's prompt is rendered on the hub but
                // written to the machine role dir through the driver, with
                // Capture store revision before rendering prompt so rules updated
                // mid-launch are still delivered once live role idles.
                let launch_hr_rev = crate::repo_note::state_dir_from_studio_dir(dir)
                    .map(|b| crate::house_rule::store_revision(&b))
                    .unwrap_or(0);
                // its fields naming machine paths (B4 slice 4). The file
                // calls block on the worker bridge, and the stage's
                // runtime is current-thread, so this runs off-thread — the
                // same rule `machine.exec` follows in `ensure`.
                let (prompt, prompt_hash, prompt_bytes, prompt_file) = match (&machine, &base) {
                    (Some(name), Some(base)) => {
                        let machine_name = name.clone();
                        let base_in = base.clone();
                        let unavail =
                            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let exec = self.tracked_exec_bridge(unavail.clone());
                        let files = self.tracked_file_bridge(unavail.clone());
                        let hub_dir = dir.to_path_buf();
                        let studio_in = studio.to_string();
                        let cwd_in = cwd.clone();
                        let start_in = start.clone();
                        let state_in = state.clone();
                        let resume = start.resume.is_some();
                        let devin = start.actor.runner == "devin";
                        let res = tokio::task::spawn_blocking(move || {
                            machine_prompt(
                                &machine_name,
                                &base_in,
                                exec,
                                files,
                                &hub_dir,
                                &studio_in,
                                &cwd_in,
                                &start_in,
                                &state_in,
                                resume,
                                devin,
                            )
                        })
                        .await
                        .map_err(|e| Fail::refused(format!("machine prompt task: {e}")))?;
                        if unavail.load(std::sync::atomic::Ordering::Relaxed)
                            || matches!(res, Err(Fail::Unavailable(_)))
                        {
                            self.mark_machine_down(machine.as_deref(), now_ms);
                            return Ok(());
                        }
                        res?
                    }
                    _ => {
                        let p = hub_prompt(dir, studio, start, state)?;
                        (p.first, p.hash, p.bytes, p.file)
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
                        match &machine {
                            // A machine role's prompt file is on the
                            // machine; the notice names that path (the
                            // role reads it there) without touching it.
                            Some(_) => Some(machine_prompt_notice_body(start, &file)),
                            None => Some(prompt_notice_body(dir, start, &file)?),
                        }
                    }
                    _ => None,
                };
                let studio_dir = dir.to_string_lossy();
                // A machine role's runner plans from the machine paths
                // (its role dir, the machine's `backlot`); a hub role's
                // stay the hub's own.
                let (launch_studio_dir, launch_machine) = match &base {
                    Some(base) if machine.is_some() => {
                        (base.trim_end_matches('/').to_string(), true)
                    }
                    _ => (studio_dir.into_owned(), false),
                };
                let studio_dir = launch_studio_dir;
                let explicit_compact = state.studio.as_ref().and_then(|s| {
                    backlot_model::compaction::explicit_for_role(&s.compaction, &start.role)
                });
                let ctx = LaunchCtx {
                    machine: launch_machine,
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
                    compact_tokens: explicit_compact,
                };
                let compact_tokens = runners::compact_tokens_for(&ctx);
                if start.resume.is_some()
                    && matches!(start.kind, RoleKind::Director | RoleKind::Writer)
                {
                    let _ = crate::repo_note::sync_studio_snapshot(
                        dir,
                        &crate::repo_note_members::snapshot_repos(state, dir, &start.repo),
                    );
                }
                let grants: Vec<backlot_model::event::PermitRecord> =
                    backlot_model::permit::grants_for(
                        state,
                        &backlot_model::permit::role_key(state, &start.role),
                    )
                    .into_iter()
                    .cloned()
                    .collect();
                let readonly_profile =
                    runners::is_readonly_profile(&start.actor.permission_profile);
                let planned = runners::plan(&start.actor, &ctx).map(|mut launch| {
                    if !readonly_profile {
                        runners::apply_permits(&mut launch, &start.actor.runner, &grants);
                    }
                    launch
                });
                let launch_runner_env = if machine.is_some() {
                    Ok(std::collections::BTreeMap::new())
                } else {
                    self.runner_env(&start.actor.runner)
                };
                let launch_runner_env = launch_runner_env.map(|mut env| {
                    if start.kind == RoleKind::Actor
                        && let Some(home) = self.env_vars.get("HOME")
                    {
                        runners::cargo_pins::overlay_launch_env(&mut env, ctx.checks, home);
                    }
                    env
                });
                match runners::decide_start(
                    planned,
                    &start.actor.runner,
                    launch_runner_env,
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
                            .launch(
                                LaunchCall {
                                    studio,
                                    dir,
                                    state,
                                    start: &start,
                                    launch: launch.as_ref(),
                                    runner_env,
                                    prompt_hash,
                                    prompt_bytes,
                                    compact_tokens,
                                    cwd: &cwd,
                                    prompt_notice,
                                },
                                now_ms,
                            )
                            .await?
                        {
                            *real_slot_free = true;
                        } else if launch_hr_rev > 0
                            && let Some(hr_base) = crate::repo_note::state_dir_from_studio_dir(dir)
                        {
                            let _ = crate::house_rule::record_studio_role_revision(
                                &hr_base,
                                studio,
                                &start.role,
                                launch_hr_rev,
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
