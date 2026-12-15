//! The `backlot` studio commands. `maybe_run` returns `None` unless the
//! first argument is exactly a studio command word; otherwise it parses,
//! executes and maps the result to an exit code: 0 done, 1 refused,
//! 2 usage error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use backlot_model::EventBy;
use backlot_model::state::StudioState;
use hc_proto::client::CallError;

use crate::args::{Cmd, Common};
use crate::commands;
use crate::link;
use crate::render;
use crate::store::{self, StoreError};

/// First argument words handled by the studio layer. Anything else is
/// left for the TUI's own argument parsing.
pub(crate) const COMMANDS: &[&str] = &[
    "studio",
    "halt",
    "resume",
    "req",
    "plan",
    "dispatch",
    "report",
    "ask",
    "tell",
    "decide",
    "repo-note",
    "house-rule",
    "msg",
    "progress",
    "task",
    "cast",
    "deliver",
    "verdict",
    "dispute",
    "block",
    "review",
    "correct",
    "check-run",
    "artifact",
    "evidence",
    "status",
    "records",
    "metrics",
    "digest",
    "scorecard",
    "finding",
    "stage",
    "priority",
    "reopen",
    "close",
    "restart",
    "recast",
    "approve",
    "attention",
    "hook",
    "guard",
    "hollywood",
    "card",
    "design",
    "permit",
    "perms",
    "runners",
    "repos",
    "guide",
    "skill",
    "server",
    "machine",
];

/// Failure with its exit code: `Usage` → 2, `Refused`/`Core` → 1.
/// `Core` marks a lost hc connection — inside a stage tick it is the
/// one failure that still ends the stage; everything else is a
/// per-studio error the tick logs and walks past.
#[derive(Debug)]
pub enum Fail {
    Usage(String),
    Refused(String),
    Core(String),
    /// Hub or machine core is temporarily unreachable (distinct from a refusal).
    Unavailable(String),
}

impl Fail {
    pub fn usage(msg: impl Into<String>) -> Self {
        Fail::Usage(msg.into())
    }
    pub fn refused(msg: impl Into<String>) -> Self {
        Fail::Refused(msg.into())
    }
    pub fn core(msg: impl Into<String>) -> Self {
        Fail::Core(msg.into())
    }
    pub fn unavailable(msg: impl Into<String>) -> Self {
        Fail::Unavailable(msg.into())
    }
    /// The message for logging or reporting.
    pub fn message(&self) -> &str {
        match self {
            Fail::Usage(m) | Fail::Refused(m) | Fail::Core(m) | Fail::Unavailable(m) => m,
        }
    }
    /// A failed core call into the right failure: a dead wire —
    /// `Closed` or `Protocol` — is `Core`, the one error a stage tick
    /// must not walk past; a machine/proxy `unavailable` RPC is
    /// `Unavailable`; anything else is one studio's `Refused`.
    pub fn call(e: CallError) -> Self {
        match e {
            CallError::Closed | CallError::Protocol(_) => {
                Fail::core(format!("core call failed: {e}"))
            }
            CallError::Rpc(ref rpc) if rpc.is_kind(hc_proto::jsonrpc::error_kind::UNAVAILABLE) => {
                Fail::unavailable(format!("core call failed: {e}"))
            }
            _ => Fail::refused(format!("core call failed: {e}")),
        }
    }
}

/// Environment for the command; the real one is `std::env`, tests pass
/// a map (process env is global and racy under parallel tests).
#[derive(Debug, Default)]
pub struct Env {
    pub vars: BTreeMap<String, String>,
}

impl Env {
    pub fn process() -> Self {
        Env {
            vars: std::env::vars().collect(),
        }
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }
}

/// Studio names are `[a-z0-9_-]{1,16}` starting alphanumeric
/// (terminal names are `bl-<studio>-<role>`, limit 32). Checked
/// before any path is built so a name can never escape the state
/// directory or spell an option downstream (D17a).
pub fn valid_studio_name(name: &str) -> bool {
    (1..=16).contains(&name.len())
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

pub(crate) fn check_studio_name(name: &str) -> Result<String, Fail> {
    if valid_studio_name(name) {
        Ok(name.to_string())
    } else {
        Err(Fail::usage(format!(
            "bad studio name '{name}': want [a-z0-9_-]{{1,16}}"
        )))
    }
}

/// An hc machine name for `studio new --machine` (B4): 1–64 ASCII
/// letters, digits, `.`, `_` or `-`, starting with a letter or digit.
/// It becomes the `on` of `terminal.run` and the prefix of every
/// recorded address (`<machine>/t7`), so an empty name or one with a
/// `/` would record an address that names some other terminal.
pub fn valid_machine_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The acting agent's name: lowercase letters, digits and `-`, 1–32
/// characters. Anything else could not be told apart from a role in a
/// record.
pub fn valid_via(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The `via` an event carries: `agent:<name>` on events written
/// `--as user`, from `--via` (or `BACKLOT_VIA`). Any other caller — a
/// role, the stage — carries none, so a role cannot claim the person's
/// seat by setting the variable. A bad name is a usage error.
pub(crate) fn via_for(common: &Common, env: &Env, role: &str) -> Result<Option<String>, Fail> {
    let raw = common.via.clone().or_else(|| {
        env.get("BACKLOT_VIA")
            .filter(|s| !s.is_empty())
            .map(String::from)
    });
    let Some(name) = raw else {
        return Ok(None);
    };
    if !valid_via(&name) {
        return Err(Fail::usage(format!(
            "bad via '{name}': want [a-z0-9-]{{1,32}}"
        )));
    }
    Ok((role == "user").then(|| format!("agent:{name}")))
}

/// The resolved caller: `BACKLOT_STUDIO`, `BACKLOT_ROLE`,
/// `BACKLOT_TASK`, overridable by `--studio`, `--as`, `--task`.
pub struct Caller {
    pub studio: String,
    pub role: String,
    pub task: Option<String>,
    pub session: Option<String>,
    pub via: Option<String>,
}

impl Caller {
    pub fn doc_user(studio: impl Into<String>) -> Self {
        Caller {
            studio: studio.into(),
            role: "user".into(),
            task: None,
            session: None,
            via: Some("doc".into()),
        }
    }

    pub fn by(&self) -> EventBy {
        EventBy {
            role: self.role.clone(),
            session: self.session.clone(),
            via: self.via.clone(),
        }
    }
}

/// A pinned identity cannot be claimed away: once `BACKLOT_ROLE`,
/// `BACKLOT_STUDIO` or `BACKLOT_TASK` is set — every role terminal
/// gets its own — the matching `--as`, `--studio` or `--task` flag
/// must be absent or equal. With the variable unset the flag works
/// as it always has: the user's own shell and the panel pass `--as`
/// with no `BACKLOT_ROLE`.
pub(crate) fn check_identity(common: &Common, env: &Env) -> Result<(), Fail> {
    for (flag, arg, var) in [
        ("--as", &common.role, "BACKLOT_ROLE"),
        ("--studio", &common.studio, "BACKLOT_STUDIO"),
        ("--task", &common.task, "BACKLOT_TASK"),
    ] {
        if let (Some(flag_value), Some(pinned)) = (arg.as_deref(), env.get(var))
            && flag_value != pinned
        {
            return Err(Fail::refused(format!(
                "{flag} '{flag_value}' disagrees with {var} '{pinned}'"
            )));
        }
    }
    Ok(())
}

pub(crate) fn caller(common: &Common, env: &Env, need_task: bool) -> Result<Caller, Fail> {
    let studio = check_studio_name(
        &common
            .studio
            .clone()
            .or_else(|| env.get("BACKLOT_STUDIO").map(String::from))
            .ok_or_else(|| Fail::usage("missing studio: set BACKLOT_STUDIO or pass --studio"))?,
    )?;
    let role = common
        .role
        .clone()
        .or_else(|| env.get("BACKLOT_ROLE").map(String::from))
        .ok_or_else(|| Fail::usage("missing role: set BACKLOT_ROLE or pass --as"))?;
    let task = common
        .task
        .clone()
        .or_else(|| env.get("BACKLOT_TASK").map(String::from));
    if need_task && task.is_none() {
        return Err(Fail::usage("missing task: set BACKLOT_TASK or pass --task"));
    }
    let via = via_for(common, env, &role)?;
    Ok(Caller {
        studio,
        role,
        task,
        session: env.get("HC_TERMINAL_ID").map(String::from),
        via,
    })
}

/// Studio name only (for `studio new` and `status`).
pub(crate) fn studio_name(common: &Common, env: &Env) -> Result<String, Fail> {
    check_studio_name(
        &common
            .studio
            .clone()
            .or_else(|| env.get("BACKLOT_STUDIO").map(String::from))
            .ok_or_else(|| Fail::usage("missing studio: set BACKLOT_STUDIO or pass --studio"))?,
    )
}

fn refused<E: ToString>(e: E) -> Fail {
    Fail::refused(e.to_string())
}

/// `stage start` and `stage run` are a person's: an actor or writer
/// key never launches or is the stage (S9b).
pub(crate) fn check_stage_caller(common: &Common, env: &Env) -> Result<(), Fail> {
    let role = common
        .role
        .clone()
        .or_else(|| env.get("BACKLOT_ROLE").map(String::from));
    // Hollywood is an overseer, never the stage (D13).
    if let Some(role) = role
        && (role == "writer"
            || role == "hollywood"
            || backlot_model::state::actor_task(&role).is_some())
    {
        return Err(Fail::refused(format!(
            "role '{role}' cannot do this; the user, the producer or the director can"
        )));
    }
    Ok(())
}

impl From<StoreError<Fail>> for Fail {
    fn from(e: StoreError<Fail>) -> Fail {
        match e {
            StoreError::Io(e) => refused(e),
            StoreError::Corrupt(c) => refused(c),
            StoreError::Refused(r) => refused(r),
            StoreError::Build(f) => f,
        }
    }
}

impl From<StoreError<Fail, backlot_model::hollywood::HRefusal>> for Fail {
    fn from(e: StoreError<Fail, backlot_model::hollywood::HRefusal>) -> Fail {
        match e {
            StoreError::Io(e) => refused(e),
            StoreError::Corrupt(c) => refused(c),
            StoreError::Refused(r) => refused(r),
            StoreError::Build(f) => f,
        }
    }
}

pub(crate) fn load(dir: &Path) -> Result<StudioState, Fail> {
    store::load_state(dir).map_err(|e| match e {
        StoreError::Io(e) => refused(e),
        StoreError::Corrupt(c) => refused(c),
        _ => refused("unexpected error"),
    })
}

/// The state base for one command: the override, else one connection
/// for the core id (`--session`/`--remote` apply as the TUI's do).
pub(crate) fn base(env: &Env, common: &Common) -> Result<PathBuf, Fail> {
    link::state_dir_sync(
        env,
        common.session.as_deref().map(std::ffi::OsStr::new),
        common.remote.as_deref(),
    )
}

/// The base the named studio actually lives under: `base` itself when
/// its log sits there, else the one sibling core directory that has
/// it — a studio made under another hc session resolves without the
/// user knowing which core id it was. `BACKLOT_STATE_DIR`, `--session`
/// and `--remote` pin the base and skip the scan; several sibling hits
/// refuse with the core ids so `--session` can disambiguate. `name`
/// must already be a checked studio name.
pub(crate) fn resolve_base(
    env: &Env,
    common: &Common,
    base: &Path,
    name: &str,
) -> Result<PathBuf, Fail> {
    if store::studio_dir(base, name).join("events.jsonl").is_file() {
        return Ok(base.to_path_buf());
    }
    if env.get("BACKLOT_STATE_DIR").is_some() || common.session.is_some() || common.remote.is_some()
    {
        return Err(Fail::refused(format!("no studio '{name}'")));
    }
    let root = store::root_dir(&env.vars);
    let mut cores: Vec<String> = std::fs::read_dir(&root)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|core| {
                    !crate::server_lock::is_pointer_dir(&root.join(core))
                        && store::studio_dir(&root.join(core), name)
                            .join("events.jsonl")
                            .is_file()
                })
                .collect()
        })
        .unwrap_or_default();
    cores.sort();
    match cores.as_slice() {
        [] => Err(Fail::refused(format!("no studio '{name}'"))),
        [core] => Ok(root.join(core)),
        _ => Err(Fail::refused(format!(
            "studio '{name}' exists under several cores ({}) — pick one with --session",
            cores.join(", ")
        ))),
    }
}

/// The driver a studio's range/cast/deliver gate runs git through for the
/// **local** `backlot` verb: a [`crate::driver::LocalDriver`] for a hub
/// studio; for a machine studio, an [`crate::driver::HcRemoteDriver`] whose
/// git runs `machine.exec{on}`.
///
/// B4 slice 5: a machine role no longer runs these verbs locally — its
/// `backlot` posts the request through its own document pair and the hub
/// runs the gate with `remote_git::driver_for`, on the machine. This stays
/// for the person's own `backlot deliver`/`cast` on the hub, which still
/// reaches a machine studio's work area. A caller already inside an async
/// runtime (the request queue) cannot block a new one here, so it keeps the
/// hub driver.
fn gate_driver(state: &backlot_model::state::StudioState) -> Box<dyn crate::driver::MachineDriver> {
    let git = crate::driver::shared_git();
    let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
    let Some(machine) = machine else {
        return Box::new(crate::driver::LocalDriver::with_git(git));
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        // A machine role goes through the queue (B4 slice 5); its gate runs
        // on the hub with `remote_git::driver_for`, never here.
        return Box::new(crate::driver::LocalDriver::with_git(git));
    }
    // The terminal carries the core pin (`HC_SESSION`/`HC_CORE_SOCKET`);
    // one connection gives the `machine.exec` bridge. A failure leaves the
    // local runner, whose git then reports the machine path as missing and
    // the check refuses with a clear error rather than pretending.
    match crate::link::runtime().and_then(|rt| {
        rt.block_on(async { crate::link::connect(&crate::cli::Env::process(), None, None).await })
    }) {
        Ok(link) => Box::new(crate::driver::HcRemoteDriver::with_exec(
            machine,
            git,
            crate::remote_git::client_bridge(link.client),
        )),
        Err(_) => Box::new(crate::driver::LocalDriver::with_git(git)),
    }
}

/// The hub studio dir a studio's work areas sit under, or its machine base
/// for a machine studio — the `work/<task>` root the range gate reads.
pub(crate) fn work_root(state: &backlot_model::state::StudioState, hub_dir: &Path) -> PathBuf {
    match crate::remote_git::work_base(state.studio.as_ref(), hub_dir) {
        Some(base) => base,
        None => hub_dir.to_path_buf(),
    }
}

/// Run the command; the string is printed on stdout on success.
pub fn run(args: &[String], env: &Env) -> Result<String, Fail> {
    run_stdin(args, env, None)
}

/// Test entry point with the process ancestry made explicit. Production
/// callers use [`run`], which builds the real reader inside `run_stdin`.
#[cfg(test)]
pub(crate) fn run_with_ancestry(
    args: &[String],
    env: &Env,
    ancestry: &crate::proc_guard::ProcessAncestry,
) -> Result<String, Fail> {
    crate::cli_run::run_stdin_with_ancestry(args, env, None, ancestry)
}

pub(crate) use crate::cli_run::run_stdin;

pub(crate) fn exec_event(
    common: Common,
    mut cmd: Cmd,
    env: &Env,
    base: &Path,
) -> Result<String, Fail> {
    let needs_task = matches!(
        cmd,
        Cmd::Deliver { .. }
            | Cmd::Verdict { .. }
            | Cmd::Dispute { .. }
            | Cmd::Block { .. }
            | Cmd::Cast { .. }
            | Cmd::Review { .. }
            | Cmd::Finding { .. }
            | Cmd::TaskSupervise
            | Cmd::TaskState { .. }
            | Cmd::Priority { .. }
    );
    // A recast is the user's — a role terminal is refused before the
    // ledger or the discovery scan is touched, exactly like `card
    // apply`. So is a `studio cast set`: it changes who plays a role.
    // A cast change's `--dry-run` writes nothing, so it stays open to
    // any role — Hollywood's rules want the diff before a card.
    let cast_set_writes = matches!(
        cmd,
        Cmd::StudioCast(crate::args::CastCmd::Set { dry_run: false, .. })
    );
    if (matches!(
        cmd,
        Cmd::Recast { .. } | Cmd::StudioCheck(_) | Cmd::StudioCoach { .. }
    ) || cast_set_writes)
        && env.get("BACKLOT_ROLE").is_some()
    {
        return Err(Fail::refused(
            "a recast is the user's — BACKLOT_ROLE is set",
        ));
    }
    if matches!(cmd, Cmd::StudioMemberAdd { .. }) && env.get("BACKLOT_ROLE").is_some() {
        return Err(Fail::refused(
            "adding a repository to a studio is the user's — BACKLOT_ROLE is set",
        ));
    }
    let caller = match &cmd {
        // `studio new` runs before any role terminal exists; the user
        // records it (`--as`/`BACKLOT_ROLE` may still override).
        Cmd::StudioNew { .. }
        | Cmd::Recast { .. }
        | Cmd::StudioCast(crate::args::CastCmd::Set { .. })
        | Cmd::StudioCheck(_)
        | Cmd::StudioMemberAdd { .. }
        | Cmd::StudioCoach { .. }
        | Cmd::StudioHold { .. }
        | Cmd::StudioUnhold
        | Cmd::StudioPark { .. }
        | Cmd::StudioUnpark { .. }
        | Cmd::StudioKind { .. }
        | Cmd::Halt { .. }
        | Cmd::Resume { .. }
        | Cmd::Design(crate::args::DesignCmd::Sign { .. })
        | Cmd::Design(crate::args::DesignCmd::Note { .. }) => {
            let role = common
                .role
                .clone()
                .or_else(|| env.get("BACKLOT_ROLE").map(String::from))
                .unwrap_or_else(|| "user".to_string());
            Caller {
                studio: studio_name(&common, env)?,
                via: via_for(&common, env, &role)?,
                role,
                task: None,
                session: env.get("HC_TERMINAL_ID").map(String::from),
            }
        }
        Cmd::Progress { source, .. } => {
            check_identity(&common, env)?;
            let env_role = env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
            let env_studio = env.get("BACKLOT_STUDIO").filter(|s| !s.is_empty());
            let role = match (env_role, env_studio) {
                (None, None) => {
                    return Err(Fail::usage(
                        "progress requires a role env: set BACKLOT_STUDIO and BACKLOT_ROLE",
                    ));
                }
                (None, Some(_)) => {
                    return Err(Fail::usage(
                        "progress requires a role env: set BACKLOT_ROLE",
                    ));
                }
                (Some(r), _) => r.to_string(),
            };
            if role == backlot_model::hollywood::HOLLYWOOD && env_studio.is_none() {
                let text = commands::read_progress_source(source)?;
                let by = backlot_model::EventBy {
                    role,
                    session: env.get("HC_TERMINAL_ID").map(String::from),
                    via: None,
                };
                let hdir = store::hollywood_dir(base);
                let event = store::append_hollywood(&hdir, |_, _| {
                    Ok::<crate::store::HPending, Fail>(crate::store::HPending {
                        event: backlot_model::hollywood::NewHollywoodEvent::new(
                            by,
                            backlot_model::hollywood::HollywoodKind::RoleProgress { text },
                        ),
                        files: Vec::new(),
                    })
                })
                .map_err(crate::hwood::store_fail)?;
                return Ok(crate::hrender::hconfirm(&event));
            }
            let studio = env_studio
                .ok_or_else(|| Fail::usage("progress requires a role env: set BACKLOT_STUDIO"))?;
            let studio = check_studio_name(studio)?;
            let task = env
                .get("BACKLOT_TASK")
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| backlot_model::state::actor_task(&role).map(String::from));
            if role == "actor" && task.is_none() {
                return Err(Fail::usage(
                    "missing task: set BACKLOT_TASK for actor progress",
                ));
            }
            Caller {
                studio,
                via: via_for(&common, env, &role)?,
                role,
                task,
                session: env.get("HC_TERMINAL_ID").map(String::from),
            }
        }
        _ => caller(&common, env, needs_task)?,
    };
    // Hollywood's one write into a studio is `tell <studio>
    // producer` (R26) — plus holding/unholding a studio's READY prompt
    // on the person's behalf. `ask` records the identical `tell` event,
    // so the command — not the ledger's role gate — is where the rest
    // is refused, ahead of any state read or file copy. A cast change's
    // `--dry-run` writes nothing and is a read, so Hollywood may run it
    // before proposing a cast card.
    if caller.role == "hollywood"
        && !matches!(&cmd, Cmd::Tell { role, .. } if role == "producer")
        && !matches!(
            &cmd,
            Cmd::StudioHold { .. }
                | Cmd::StudioUnhold
                | Cmd::StudioPark { .. }
                | Cmd::StudioUnpark { .. }
        )
        && !matches!(
            &cmd,
            Cmd::StudioCast(crate::args::CastCmd::Set { dry_run: true, .. })
        )
    {
        return Err(Fail::refused(
            "role 'hollywood' cannot do this; in a studio it may only 'tell <studio> producer'",
        ));
    }
    // Only `studio new` may create a studio directory; anything else
    // resolves the studio's real base — this core's, or the one
    // sibling core that holds it — and refuses without touching disk.
    let resolved;
    let base = if matches!(cmd, Cmd::StudioNew { .. }) {
        base
    } else {
        resolved = resolve_base(env, &common, base, &caller.studio)?;
        &resolved
    };
    if let Cmd::StudioNew {
        machine: Some(ref machine),
        install,
        dry_run: false,
        interactive: false,
        ..
    } = cmd
    {
        if caller.studio == backlot_model::hollywood::HOLLYWOOD {
            return Err(Fail::refused(
                "the name 'hollywood' is reserved for the overseer",
            ));
        }
        if caller.studio == crate::workareas::RESERVED_MACHINE_STUDIO {
            return Err(Fail::refused(
                "studio name 'bin' is reserved for machine studios (shared binary dir .../remote/bin)",
            ));
        }
        crate::machine_backlot::preflight_studio_new(&common, env, base, machine, install)?;
    }
    let dir = store::studio_dir(base, &caller.studio);
    // `deliver` checks the caller's right to record before git runs
    // — a refused role hears "cannot do this", not a git error — then
    // the task and cast, then resolves the range in the task's work
    // area. The ledger records the resolved `sha..sha`; the model
    // re-checks the role under the append lock.
    if let Cmd::Deliver { commits, .. } = &mut cmd {
        let task = caller.task.clone().unwrap_or_default();
        if commits.is_none() && (caller.task.is_none() || !dir.join("events.jsonl").exists()) {
            return Err(Fail::usage(format!(
                "missing --commits\n\n{}",
                crate::args_usage::U_DELIVER
            )));
        }
        let state = load(&dir)?;
        backlot_model::roles::may_deliver(&state, &caller.role, &task).map_err(refused)?;
        let t = state
            .tasks
            .get(&task)
            .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
        if t.cast.is_none() {
            return Err(Fail::refused(format!("task '{task}' has no cast")));
        }
        let driver = gate_driver(&state);
        let wroot = work_root(&state, &dir);
        if t.audit_for.is_some() {
            return Err(Fail::refused(format!(
                "task '{task}' is a supervision audit task: use 'backlot verdict --verdict pass|changes-requested --report ...' instead"
            )));
        }
        if t.is_readonly_or_audit() {
            if commits.is_some() {
                return Err(Fail::refused(format!(
                    "task '{task}' is readonly: omit --commits and pass --report only"
                )));
            }
            crate::range::check_readonly_clean_with(
                &*driver,
                &wroot,
                &caller.studio,
                &task,
                &state,
            )?;
            *commits = Some(String::new());
        } else {
            let Some(spec) = commits.as_deref() else {
                return Err(Fail::usage(format!(
                    "missing --commits\n\n{}",
                    crate::args_usage::U_DELIVER
                )));
            };
            *commits = Some(crate::range::check_range_with(
                &*driver,
                &wroot,
                &caller.studio,
                &task,
                &state,
                spec,
            )?);
        }
    }
    if let Cmd::AskRun {
        argv,
        cwd,
        command,
        evidence,
        ..
    } = &mut cmd
    {
        let state = load(&dir)?;
        if *evidence {
            let task_id = caller
                .task
                .clone()
                .or_else(|| backlot_model::state::actor_task(&caller.role).map(str::to_string))
                .ok_or_else(|| Fail::usage("--evidence requires --task (or an actor role)"))?;
            crate::evidence::check_ready_for_evidence(&dir, &state, &task_id, &caller.role, true)?;
        }
        let (cmd_text, eff_cwd) =
            commands::validate_ask_run(&dir, &state, &caller, env, cwd.as_deref(), argv)?;
        *cwd = Some(eff_cwd);
        *command = Some(cmd_text);
    }
    if let Cmd::AskRemote { hosts, .. } = &cmd {
        let state = load(&dir)?;
        commands::validate_ask_remote(&state, &caller, hosts)?;
    }
    // `cast` checks each accepted dependency's delivery already sits
    // on the integration branch — a cast before the merge would cut
    // the task's work area without its dependency's code. A working
    // role never reaches git: the append's role gate refuses it.
    if let Cmd::Cast { .. } = &cmd
        && backlot_model::state::actor_task(&caller.role).is_none()
        && caller.role != "writer"
    {
        let task = caller.task.clone().unwrap_or_default();
        let state = load(&dir)?;
        let driver = gate_driver(&state);
        let wroot = work_root(&state, &dir);
        crate::range::check_dependencies_with(&*driver, &wroot, &caller.studio, &state, &task)?;
    }
    // Hollywood's own ledger keeps its copy of a message it sent a
    // studio's producer (R26) — the `message.queued` just recorded is
    // the delivery record. Captured before `build` consumes the cmd.
    let h_mirror = crate::hwood::mirror_for(&caller, &cmd);
    // `studio new --ask`: the person's first message to the producer,
    // queued as the same `message.queued` a `tell producer --as user`
    // records — after `studio.created`, before its confirmation is
    // printed. The source is a file by now: `cli_run::materialize`
    // staged `--ask`'s text, and `--ask-file` already names one.
    let ask = match &cmd {
        Cmd::StudioNew {
            ask: Some(crate::args::TextSource::File(file)),
            ..
        } => Some(file.clone()),
        _ => None,
    };
    if let Some(res) = match cmd {
        Cmd::Tell {
            role,
            source,
            ask,
            note,
            answer: None,
        } if h_mirror.is_none() => {
            let file = match source {
                crate::args::TextSource::File(p) => p,
                _ => return Err(Fail::refused("internal: unresolved message source")),
            };
            Some(crate::verbs::format_tell(&crate::verbs::tell_file(
                base, env, &caller, role, file, ask, note,
            )?))
        }
        Cmd::AttentionClear { target } => Some(crate::verbs::format_attention_clear(
            &crate::verbs::attention_clear(base, &caller, target, true)?,
        )),
        Cmd::Recast {
            person,
            runner,
            model,
            effort,
            permission_profile,
            reason,
        } => {
            let (res, note) = crate::verbs::recast(
                base,
                env,
                &caller,
                person,
                runner,
                model,
                effort,
                permission_profile,
                reason,
            )?;
            Some(crate::verbs::format_recast(&res, note))
        }
        Cmd::Restart {
            person,
            fresh,
            reason,
        } => Some(crate::verbs::format_restart(&crate::verbs::restart_role(
            base, env, &caller, person, fresh, reason,
        )?)),
        Cmd::Close { person } => Some(crate::verbs::format_close(&crate::verbs::close(
            base, env, &caller, person,
        )?)),
        Cmd::Reopen { person } => Some(crate::verbs::format_reopen(&crate::verbs::reopen(
            base, env, &caller, person,
        )?)),
        Cmd::Priority { level } => Some(crate::verbs::format_task_priority(
            &crate::verbs::task_priority(base, env, &caller, level)?,
        )),
        Cmd::StudioCast(crate::args::CastCmd::Set {
            file,
            dry_run,
            json,
        }) => Some(crate::verbs::format_cast_set(&crate::verbs::cast_set(
            base, env, &caller, &file, dry_run, json,
        )?)),
        Cmd::StudioCheck(ccmd) => Some(crate::studio_check::run(base, env, &caller, ccmd)?),
        Cmd::StudioMemberAdd {
            member,
            new_repo,
            repo_name,
            reason,
            dry_run,
            json,
        } => Some(crate::studio_member::run(
            base, env, &caller, member, new_repo, repo_name, reason, dry_run, json,
        )?),
        Cmd::TaskState { change, reason }
            if matches!(
                change,
                backlot_model::event::TaskStateChange::Paused
                    | backlot_model::event::TaskStateChange::Resumed
                    | backlot_model::event::TaskStateChange::Abandoned
            ) =>
        {
            Some(crate::verbs::format_task_state(&crate::verbs::task_state(
                base, env, &caller, change, reason,
            )?))
        }
        Cmd::Design(dcmd) => Some(crate::verbs_design::run(base, env, &caller, dcmd)?),
        Cmd::Decide {
            id,
            file,
            supersedes,
            notify,
        } => Some(crate::verbs_decide::decide(
            base,
            &caller,
            &id,
            &file,
            supersedes.as_deref(),
            notify.as_deref(),
        )?),
        Cmd::RepoNote(crate::args::RepoNoteCmd::Propose {
            id,
            text,
            why,
            member,
            repo,
        }) => Some(crate::repo_note::propose_in_studio(
            base,
            &caller,
            &id,
            &text,
            &why,
            member.as_deref(),
            repo.as_deref(),
        )?),
        Cmd::TaskNew {
            title,
            task_kind,
            acceptance_file,
            depends_on,
            supervised,
            protect_paths,
            evidence_policy,
            preflight_check,
            required_artifacts,
        } => {
            let events = commands::append_task_new_with_policy(
                &dir,
                &caller,
                title,
                task_kind,
                acceptance_file,
                depends_on,
                supervised,
                commands::TaskPolicyInput {
                    protect_paths,
                    evidence_policy,
                    preflight_check,
                    required_artifacts,
                },
            )?;
            let lines: Vec<String> = events.iter().map(render::confirm).collect();
            Some(lines.join("\n"))
        }
        Cmd::Deliver {
            commits,
            report,
            checks,
            usage,
            evidence,
        } => {
            let events =
                commands::append_deliver(&dir, &caller, commits, report, checks, usage, evidence)?;
            let lines: Vec<String> = events.iter().map(render::confirm).collect();
            Some(lines.join("\n"))
        }
        Cmd::Review {
            delivery,
            verdict,
            conclusion,
            findings,
            upstream_changes,
            follow_ups,
        } => {
            let events = commands::append_review(
                &dir,
                &caller,
                delivery,
                verdict,
                conclusion,
                findings.as_deref(),
                upstream_changes.as_deref(),
                follow_ups.as_deref(),
            )?;
            let lines: Vec<String> = events.iter().map(render::confirm).collect();
            Some(lines.join("\n"))
        }
        Cmd::Verdict {
            verdict,
            report,
            findings,
            follow_ups,
            usage,
        } => {
            let events = commands::append_verdict(
                &dir,
                &caller,
                verdict,
                &report,
                findings.as_deref(),
                follow_ups.as_deref(),
                usage,
            )?;
            let lines: Vec<String> = events.iter().map(render::confirm).collect();
            Some(lines.join("\n"))
        }
        other => {
            let is_finish = matches!(other, Cmd::StudioFinish { .. });
            let studio_new_policy = if let Cmd::StudioNew {
                cast_file: Some(ref cf),
                ..
            } = other
            {
                commands::read_cast(cf).ok().and_then(|c| {
                    (!c.protected_paths.is_empty() || c.evidence_budget_per_req.is_some())
                        .then_some((c.protected_paths, c.evidence_budget_per_req))
                })
            } else {
                None
            };
            let (built, mut guard) = match other {
                c @ Cmd::StudioNew { .. } => commands::build_studio_new(&caller, c, env, base)?,
                other => (commands::build(&caller, other, env, base)?, None),
            };
            let recast_note = std::cell::Cell::new(None);
            let event = store::append(&dir, |state, seq| {
                let pending = built(state, seq)?;
                if let backlot_model::EventKind::RoleRecast { role, .. } = &pending.event.kind {
                    recast_note.set(backlot_model::recast::unstarted_note(state, role));
                }
                Ok(pending)
            })?;
            if let Some((protected_paths, evidence_budget_per_req)) = studio_new_policy {
                let by = caller.by();
                let _ = store::append(&dir, |_, _| {
                    Ok::<_, Fail>(store::Pending {
                        event: backlot_model::NewEvent::new(
                            by.clone(),
                            backlot_model::event::EventKind::StudioPolicy {
                                protected_paths: protected_paths.clone(),
                                evidence_budget_per_req,
                            },
                        ),
                        files: Vec::new(),
                    })
                })?;
            }
            if let Some(g) = guard.as_mut() {
                g.commit();
            }
            if matches!(event.kind, backlot_model::EventKind::TaskDisputed { .. }) {
                let _ = crate::supervisor_review::propose_disputes_for_studio(base, &caller.studio);
            }
            let mut out = render::confirm(&event);
            if let Some(note) = recast_note.get() {
                out.push_str(&format!(" — {note}"));
            }
            // A finish writes the capability scorecard beside the
            // ledger. Never a gate: a compute error is logged and the
            // finish stands.
            if is_finish
                && let Some(note) = crate::scorecard_cli::write_at_finish(base, &caller.studio)
            {
                out.push('\n');
                out.push_str(&note);
            }
            if let Some(file) = ask {
                let ask = commands::ask_cmd(caller.by(), file)?;
                let queued = store::append(&dir, |state, seq| ask(state, seq))?;
                out.push_str(&format!("\n{}", render::confirm(&queued)));
            }
            if let Some(file) = h_mirror {
                out.push_str(&format!(
                    "\n{}",
                    crate::hwood::mirror_tell(base, &caller.by(), &caller.studio, &file)?
                ));
            }
            return Ok(out);
        }
    } {
        return Ok(res);
    }
    unreachable!("matched arms always return")
}

/// Entry point for `main`: `None` unless argv[1] is a studio command.
/// Index of the subcommand word, skipping leading common flags such as
/// `--server <host>` or `--studio=<name>`.
pub(crate) fn command_word(args: &[String]) -> Option<usize> {
    const PREFIX_FLAGS: &[&str] = &[
        "--studio",
        "--as",
        "--task",
        "--session",
        "--remote",
        "--server",
        "--via",
    ];
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if PREFIX_FLAGS
            .iter()
            .any(|f| arg.starts_with(f) && arg.as_bytes().get(f.len()) == Some(&b'='))
        {
            i += 1;
            continue;
        }
        if PREFIX_FLAGS.contains(&arg.as_str()) {
            i += 2;
            if i > args.len() {
                return None;
            }
            continue;
        }
        return Some(i);
    }
    None
}

/// Dispatches `backlot <command> ...` when the command word is a known
/// studio verb, returning `None` when the invocation should open the TUI.
pub fn maybe_run(args: &[String]) -> Option<ExitCode> {
    let idx = command_word(args)?;
    let cmd = args[idx].as_str();
    if !COMMANDS.contains(&cmd) {
        return None;
    }
    // `hook` is the runner hook's own command (S9f): no studio, no
    // ledger, always silent, always 0 — it must never get in its
    // runner's way.
    if idx == 0 && cmd == "hook" {
        return Some(crate::hook::run(&args[1..]));
    }
    if idx == 0 && cmd == "guard" {
        return Some(crate::guard::run(&args[1..]));
    }
    let env = Env::process();
    // B4 slice 5: on a machine, a role with a token posts its ledger verbs
    // through its own document pair; the hub writes the ledger. A hub role
    // has no token and takes the ordinary path below, unchanged.
    if env.get("BACKLOT_ROLE_TOKEN").is_some()
        && let Some(code) = crate::role_dispatch::maybe_role(args, &env)
    {
        return Some(code);
    }
    Some(match run(args, &env) {
        Ok(out) => {
            if !out.is_empty() {
                println!("{out}");
            }
            ExitCode::SUCCESS
        }
        Err(Fail::Usage(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(2)
        }
        Err(Fail::Unavailable(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(crate::role_dispatch::EXIT_UNAVAILABLE)
        }
        Err(Fail::Refused(msg) | Fail::Core(msg)) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    })
}
