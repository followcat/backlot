//! Runner adapters: an actor identity becomes argv, environment and a
//! way to learn the session id — one file per runner. `plan` is pure:
//! it lays out the launch. Anything it cannot support is a `PlanError`
//! the stage records as `attention.raised`, as is a `[runner_env]`
//! config that does not parse. At most one real runner launches per
//! tick ([`decide_start`]); `fake` is exempt.

pub mod agy;
#[cfg(test)]
pub(crate) mod caps_doc;
pub(crate) mod cargo_pins;
pub(crate) mod uv_pins;
pub mod claude;
pub mod cline;
#[cfg(test)]
pub(crate) mod cline_hook;
#[cfg(not(test))]
mod cline_hook;
mod cline_hook_awk;
pub mod cmd;
mod cmd_scratch;
mod codex;
pub mod cursor;
pub mod detect;
pub(crate) mod detect_report;
pub mod devin;
#[cfg(test)]
mod devin_tests;
pub(crate) mod dialog;
mod fake;
pub(crate) mod hook_files;
pub(crate) mod normalise;
mod normalise_strip;
#[cfg(test)]
mod normalise_strip_tests;
pub mod omp;
mod omp_guard;
mod omp_guard_filter;
pub mod opencode;
pub mod pi;
mod pi_guard;
mod pi_guard_filter;
pub(crate) mod pi_hook;
mod policy;
mod probe;
mod profile;
pub(crate) mod prompt;
pub(crate) mod resolve;
pub(crate) mod splice;
pub(crate) mod work;
pub(crate) mod work_omp;
pub(crate) mod work_pi;

pub(crate) use normalise::normalise_screen;
pub(crate) use probe::{executable, find_on_path};
pub use probe::{installed, supported};
pub(crate) use prompt::prompt_detail;
pub(crate) use work::work_state;

/// The read-only commands whose coverage **every** role gets without
/// a remembered grant — the forensic reads a role needs to understand
/// a repo, a delivery or its own state without stopping at a prompt
/// (field notes 1126 §5: a producer's `git log --stat` asked the
/// person). Most are written to a runner's native allow list; the
/// exec-flag-capable families named by [`ledger_only_shell`] stay
/// logical-only and are answered by backlot after a whole-argv check.
/// Nothing here writes, moves or deletes in its covered form:
/// `git branch` is absent on purpose — `git branch -D` would come
/// with the bare prefix — and only its two listing forms are named,
/// which git refuses to combine with a delete (measured: `git branch
/// --list -D x` is a usage error, exit 129). A runner's rule syntax
/// is a prefix match on one plain command, so a `cd x && git log`, a
/// pipe or `git -C` never matches — the prompts tell the role to run
/// one plain command at a time. `backlot msg show` is also listed so
/// every role (including runners like Devin whose allowlist holds only
/// this set) can open cited messages by seq without prompting.
pub const READ_ONLY: &[&str] = &[
    "git status",
    "git log",
    "git show",
    "git diff",
    "git branch --list",
    "git branch --show-current",
    "ls",
    "rg",
    "wc",
    "head",
    "backlot msg show",
    "backlot check-run",
];

/// Extra read-only diagnostic commands pre-allowed in the `"worktree"`
/// profile (`ls`, `wc` and `head` are already in [`READ_ONLY`]).
pub const WORKTREE_DIAGNOSTICS: &[&str] = &["which", "nproc", "df", "free", "test", "ps", "tail"];

/// Whether a shell rule's program can carry exec- or write-capable
/// flags after the prefix a runner stores. Those rules are covered by
/// backlot's whole-argv auto-answer but are never written natively.
pub(crate) fn ledger_only_shell(rule: &str) -> bool {
    let prog = rule.split_whitespace().next().unwrap_or_default();
    let prog = prog.rsplit('/').next().unwrap_or(prog);
    matches!(prog, "find" | "fd" | "rg" | "sort" | "tar" | "sed")
}

/// The fixed read-only rules narrow enough for a native runner prefix.
pub(crate) fn native_read_only() -> impl Iterator<Item = &'static str> {
    READ_ONLY
        .iter()
        .copied()
        .filter(|rule| !ledger_only_shell(rule))
}

/// Runners whose `"worktree"` `permission_profile` emits the exact same
/// settings/flags as `"standard"` — either because their standard mode
/// already auto-approves inside the role's own worktree (devin's
/// `smart`, agy's `always-proceed`, cline's `--yolo`), or because no
/// safe auto mode exists that keeps file writes inside the worktree
/// (codex under `workspace-write`, opencode).
pub(crate) const IDENTICAL_WORKTREE_RUNNERS: &[&str] =
    &["devin", "agy", "cline", "omp", "pi", "codex", "opencode"];

/// Worktree-scoped shell command stems pre-allowed in `"worktree"` for
/// runners whose matcher splits compound commands per segment:
/// `cd <cwd>` plus `git -C <cwd> <read>` for every git read in
/// [`READ_ONLY`]. Returns empty when `role == "hollywood"` or `cwd` is
/// empty, relative, contains whitespace/shell metacharacters, or fails
/// `expressible`.
pub(crate) fn worktree_scoped_commands(
    role: &str,
    cwd: &str,
    expressible: impl Fn(&str) -> bool,
) -> Vec<String> {
    if role == "hollywood"
        || cwd.is_empty()
        || !std::path::Path::new(cwd).is_absolute()
        || cwd.chars().any(|c| {
            c.is_whitespace() || matches!(c, '\'' | '"' | ';' | '&' | '|' | '<' | '>' | '$' | '`')
        })
        || !expressible(cwd)
    {
        return Vec::new();
    }
    let mut cmds = vec![format!("cd {cwd}")];
    for ro in READ_ONLY {
        if let Some(sub) = ro.strip_prefix("git ") {
            cmds.push(format!("git -C {cwd} {sub}"));
        }
    }
    cmds
}

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use backlot_model::ActorIdentity;
use backlot_model::caps::CompactionControl;

/// How far before a role's `started_ms` a session file's birth time
/// may fall and still count. The kernel's file clock is coarse and
/// can lag `SystemTime::now()` by a tick (1–10 ms), so a file written
/// a few ms after the start record can carry an earlier birth time.
/// 2 s covers that with room for a loaded machine, and stays far
/// below the gap between two real launches — the `taken` set still
/// keeps another role's id out.
pub(crate) const BIRTH_SLACK_MS: u64 = 2_000;

/// Whether a file timestamp `ms` is old enough to rule it out for a
/// role that started at `started_ms` — anything more than
/// [`BIRTH_SLACK_MS`] before the start.
pub(crate) fn predates_start(ms: u64, started_ms: u64) -> bool {
    ms.saturating_add(BIRTH_SLACK_MS) < started_ms
}

/// How to start one role's terminal program.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub argv: Vec<String>,
    /// Runner-specific environment on top of the role's.
    pub env: BTreeMap<String, String>,
    /// How the role's session id becomes known.
    pub session: Session,
    /// The per-session hook files to write before `terminal.run`
    /// (S9f) — `None` for runners with no hooks.
    pub hooks: Option<HookSetup>,
    /// Filesystem work the launch needs before `terminal.run`,
    /// beyond the hook pair — cursor's isolated tree. `None` for
    /// runners with none.
    pub prep: Option<Prep>,
}

/// Per-launch filesystem work, computed in `plan` — where paths
/// and rule lists are known — and run before `terminal.run`; a
/// failure is the caller's attention, not a started role.
#[derive(Debug, Clone, PartialEq)]
pub enum Prep {
    /// cursor's isolated config/data/sandbox tree, its
    /// `cli-config.json` permissions and its MCP-off list.
    Cursor(cursor::CursorPrep),
    /// cmd's workdir `.commandcode/settings.json` — the role's
    /// allow rules, its MCP-server deny mask and the directories the
    /// permission check may read past the workspace.
    Cmd(cmd::CmdPrep),
    /// cline's work-area hook, its MCP mask file and signals file.
    Cline(cline::ClinePrep),
    /// omp's per-role `--config` overlay and private session tree.
    Omp(omp::OmpPrep),
    /// pi's per-role `pi-agent`, `pi-sessions`, `pi-hook.sh` and `pi-guard.js`.
    Pi(pi::PiPrep),
    /// agy's workdir `.agy-settings.<role>.json` and `.agents/hooks.json`.
    Agy(agy::AgyPrep),
    /// devin's workdir `.devin/config.local.json`.
    Devin(devin::DevinPrep),
}

/// Non-fatal prep condition the stage logs or surfaces as an Info attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrepNote {
    CursorDirOpen,
    HooksUnavailable(&'static str),
}

/// Run the launch's prep; the error string is the attention's
/// detail. It never holds content read from a runner's files.
pub(crate) fn prepare(prep: &Prep) -> Result<Option<PrepNote>, String> {
    prepare_with(&crate::driver::LocalDriver::new(), prep, None)
}

/// [`prepare`] through a driver, so a machine role's prep files land on
/// the machine (B4 slice 4). `backlot` overrides the hook command's
/// program — the machine's shared `.../remote/bin/backlot` — when given.
pub(crate) fn prepare_with(
    driver: &dyn crate::driver::MachineDriver,
    prep: &Prep,
    backlot: Option<&str>,
) -> Result<Option<PrepNote>, String> {
    match prep {
        Prep::Cursor(p) => {
            cursor::prepare_with(driver, p).map(|open| open.then_some(PrepNote::CursorDirOpen))
        }
        Prep::Cmd(p) => cmd::prepare_with(driver, p, backlot),
        Prep::Cline(p) => cline::prepare_with(driver, p).map(|_| None),
        Prep::Omp(p) => omp::prepare_with(driver, p).map(|_| None),
        Prep::Pi(p) => pi::prepare_with(driver, p).map(|_| None),
        Prep::Agy(p) => agy::prepare_with(driver, p, backlot),
        Prep::Devin(p) => devin::prepare_with(driver, p, backlot),
    }
}

/// The signals file a launch's hook writes to, for truncating on start/resume
/// when the runner uses `prep` rather than `HookSetup`.
pub(crate) fn prep_signals_file(prep: &Prep) -> Option<&std::path::Path> {
    match prep {
        Prep::Agy(p) => Some(&p.signals),
        Prep::Cmd(p) => Some(&p.signals),
        Prep::Devin(p) => Some(&p.signals),
        Prep::Cursor(p) => Some(&p.signals),
        Prep::Cline(_) => None,
        Prep::Omp(_) => None,
        Prep::Pi(_) => None,
    }
}

/// Truncate a hook runner's `signals.jsonl` before launching or resuming.
pub(crate) fn truncate_signals(path: &std::path::Path) -> std::io::Result<()> {
    truncate_signals_with(&crate::driver::LocalDriver::new(), path)
}

/// [`truncate_signals`] through a [`MachineDriver`], so the empty file
/// lands on the machine the role runs on.
pub(crate) fn truncate_signals_with(
    driver: &dyn crate::driver::MachineDriver,
    path: &std::path::Path,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        driver.create_dir_all(parent)?;
    }
    driver.write_file(path, b"")
}

/// The attention reason a failed `prepare` raises — each runner
/// names its own.
pub(crate) fn prep_failed_reason(prep: &Prep) -> &'static str {
    match prep {
        Prep::Cursor(_) => cursor::CURSOR_PREP_FAILED,
        Prep::Cmd(_) => cmd::CMD_PREP_FAILED,
        Prep::Cline(_) => cline::CLINE_PREP_FAILED,
        Prep::Omp(_) => omp::OMP_PREP_FAILED,
        Prep::Pi(_) => pi::PI_PREP_FAILED,
        Prep::Agy(_) => agy::AGY_PREP_FAILED,
        Prep::Devin(_) => devin::DEVIN_PREP_FAILED,
    }
}

/// A hook-capable launch's per-session files: the settings file the
/// argv's `--settings` names and the signals file its hook command
/// appends to. Both live under `roles/<role>/` in the studio
/// directory and are rewritten — the settings — or truncated — the
/// signals — at every start and resume, so a moved binary or
/// studio directory heals on the next launch.
#[derive(Debug, Clone, PartialEq)]
pub struct HookSetup {
    /// `roles/<role>/claude-settings.json` — the `--settings` argv
    /// value and where `content` lands.
    pub settings: PathBuf,
    /// `roles/<role>/signals.jsonl` — the hook command's `--file`.
    pub signals: PathBuf,
    /// The settings file's JSON content.
    pub content: String,
    /// The hook command inside `content` — the fake runner gets it
    /// as `BACKLOT_HOOK_CMD`.
    pub command: String,
    /// When true, this launch runs under `Profile::Readonly` so `apply_permits`
    /// never widens `--allowedTools` with studio-scoped Shell/Edit/Path grants.
    pub readonly: bool,
}

/// Whether `raw` names the read-only permission profile.
pub(crate) fn is_readonly_profile(raw: &str) -> bool {
    profile::Profile::parse(raw).is_ok_and(profile::Profile::is_readonly)
}

/// Where the session id a start records comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Session {
    /// The adapter chose it at launch; `role.started` carries it.
    Chosen(String),
    /// The runner assigns it; the stage looks for it after launch
    /// and records `role.session`.
    PostLaunch,
}

impl Launch {
    /// The session id to record at launch, when the adapter chose one.
    pub fn session_id(&self) -> Option<String> {
        match &self.session {
            Session::Chosen(id) => Some(id.clone()),
            Session::PostLaunch => None,
        }
    }
}

/// What a launch needs besides the actor identity.
pub struct LaunchCtx<'a> {
    /// The role's terminal name (`bl-<studio>-<role>`).
    pub terminal: &'a str,
    /// The working directory the terminal gets.
    pub cwd: &'a str,
    /// The first prompt: inline text for most runners; for `devin`,
    /// the path of a file the caller already wrote (`--prompt-file`).
    pub prompt: Option<&'a str>,
    /// A session id to resume instead of starting fresh.
    pub resume: Option<&'a str>,
    /// The studio's state directory, resolved with the base
    /// ([`crate::daemon::resolved_base`]) — prompts, messages and
    /// requirement files live under it. Only claude's `Read` rule
    /// uses it today.
    pub studio_dir: &'a str,
    /// The stage's own environment, for adapters that scrub
    /// inherited markers.
    pub stage_env: &'a BTreeMap<String, String>,
    /// The role's ledger key — `actor-<task>-c<n>`, `director`, … —
    /// the pre-allow rules choose on it. Only claude uses it today.
    pub role: &'a str,
    /// The studio's declared checks, verbatim — the rules their
    /// `run` strings become. Only claude uses it today.
    pub checks: &'a [backlot_model::event::CheckDecl],
    /// Whether `[stage] answer_trust` is on — adapters that trust
    /// the role's work area at launch (`agy`) omit trust when `false`.
    pub answer_trust: bool,
    /// Whether this role runs on another machine (`host-b`). A machine
    /// role's hook commands and shims name the machine's shared `backlot` —
    /// `.../remote/bin/backlot` beside `.../remote/<studio>/` — not this exe,
    /// and its prep files land on the machine's work area and role dir (B4 slices 4, 8).
    pub machine: bool,
    /// Explicit compaction threshold in tokens from `[compaction]` or
    /// `[hollywood] compact_tokens`. `None` falls back to the built-in
    /// role-kind default, which `[runner_env.<runner>]` may overwrite.
    pub compact_tokens: Option<u32>,
}

/// Compaction threshold in tokens for `ctx`: explicit cast/config value when
/// set, else the built-in default for `ctx.role`.
pub(crate) fn compact_tokens_for(ctx: &LaunchCtx) -> u32 {
    ctx.compact_tokens
        .unwrap_or_else(|| backlot_model::compaction::default_for_role(ctx.role))
}

/// Runner-specific environment variable `(name, value)` carrying a compaction
/// threshold in tokens for `identity`, if the runner honours one via env.
pub(crate) fn compaction_env(
    identity: &ActorIdentity,
    tokens: u32,
) -> Option<(&'static str, String)> {
    match identity.runner.as_str() {
        "agy" => Some(("AGY_CLI_AUTO_COMPACT_OVERRIDE", tokens.to_string())),
        "claude" => Some((
            "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
            claude::compact_pct(&identity.model, tokens).to_string(),
        )),
        _ => None,
    }
}

/// The compaction threshold a launch actually applies, as recorded in
/// `compact_tokens` telemetry: `None` when the runner has no compaction
/// control or is unknown, `ctx_tokens` for a runner whose flag carries
/// it, the parsed environment value for a runner that takes tokens via
/// environment, and the stage's resolved count for a percentage runner
/// only while its environment still carries the matching percentage.
/// The environment is the launch's final one, so an explicit `[compaction]`
/// value wins over `[runner_env.<runner>]`, which wins over the default
/// exactly as `apply_compaction_override` ordered them.
pub(crate) fn effective_compact_tokens(
    actor: &ActorIdentity,
    ctx_tokens: u32,
    env: &BTreeMap<String, String>,
) -> Option<u32> {
    let caps = backlot_model::caps::get(&actor.runner)?;
    match caps.compaction {
        CompactionControl::None => None,
        CompactionControl::EnvTokens(key) => env.get(key)?.parse().ok(),
        CompactionControl::FlagTokens(_) | CompactionControl::SettingsFile(_) => Some(ctx_tokens),
        CompactionControl::EnvPct(key) => {
            let pct = claude::compact_pct(&actor.model, ctx_tokens).to_string();
            (env.get(key) == Some(&pct)).then_some(ctx_tokens)
        }
    }
}

/// Re-apply an explicit cast/config compaction override after `[runner_env]`,
/// enforcing precedence: explicit cast > `[runner_env.<runner>]` > default.
pub(crate) fn apply_compaction_override(
    env: &mut BTreeMap<String, String>,
    identity: &ActorIdentity,
    explicit_tokens: Option<u32>,
) {
    if let Some(tokens) = explicit_tokens
        && let Some((key, value)) = compaction_env(identity, tokens)
    {
        env.insert(key.into(), value);
    }
}

impl LaunchCtx<'_> {
    /// The `backlot` program a role's hooks and shims name: the machine's
    /// shared `.../remote/bin/backlot` for a machine role (B4 slice 8),
    /// this exe's live path otherwise.
    pub fn backlot_exe(&self) -> String {
        if self.machine {
            return crate::workareas::machine_bin_for_base(self.studio_dir);
        }
        let raw = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("backlot"));
        claude::live_exe(raw, |p| p.exists())
            .to_string_lossy()
            .into_owned()
    }
}

/// A role that cannot start, as `attention.raised` records it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanError {
    /// The attention's reason — one of the constants below.
    pub reason: &'static str,
    /// Its detail.
    pub detail: String,
}

/// The runner has no adapter.
pub const RUNNER_NOT_SUPPORTED: &str = "runner not supported";
/// The runner's table has no row for this permission profile.
pub const PROFILE_NOT_SUPPORTED: &str = "permission profile not supported";
/// `<state base>/config.toml` did not parse as `[runner_env]` maps.
pub const CONFIG_MALFORMED: &str = "config malformed";

impl PlanError {
    fn runner(runner: &str, ctx: &LaunchCtx) -> Self {
        PlanError {
            reason: RUNNER_NOT_SUPPORTED,
            detail: format!(
                "runner '{runner}' is not supported yet (role terminal '{}' would need it)",
                ctx.terminal
            ),
        }
    }

    fn profile(profile: &str) -> Self {
        PlanError {
            reason: PROFILE_NOT_SUPPORTED,
            detail: format!("unknown permission profile '{profile}'"),
        }
    }

    fn config(detail: String) -> Self {
        PlanError {
            reason: CONFIG_MALFORMED,
            detail,
        }
    }
}

/// `decide_start`'s verdict for one pending role.
#[derive(Debug, PartialEq)]
pub enum StartDecision {
    /// One attention record (the caller dedups open ones per role).
    Attention(PlanError),
    /// A real launch already went out this tick — or this runner
    /// already has a live role in the same folder still waiting on
    /// its post-launch id; retry next tick, reconcile re-derives it.
    Defer,
    /// `terminal.run` with this argv and the merged runner env.
    Launch {
        launch: Box<Launch>,
        /// The `[runner_env.<runner>]` map from config.toml.
        runner_env: BTreeMap<String, String>,
    },
}

/// Whether the runner's session id is assigned after launch
/// (`Session::PostLaunch` on a `Launch`; this answers the same
/// question for a live role that only has its actor identity).
pub fn post_launch_session(runner: &str) -> bool {
    backlot_model::caps::get(runner).is_some_and(|c| c.post_launch_session())
}

/// The tick's decision for one pending start. Plan and config errors
/// do not spend the launch slot — only a start that can actually run
/// takes it, so a broken role never starves the others. `blocked`
/// holds every `(runner, working directory)` where a live role of a
/// post-launch runner still has no session id and has not hit its
/// attention: two such roles in one folder could claim the same
/// session, so the second waits.
pub fn decide_start(
    planned: Result<Launch, PlanError>,
    runner: &str,
    runner_env: Result<BTreeMap<String, String>, String>,
    real_slot_free: &mut bool,
    blocked: &BTreeSet<(String, String)>,
    cwd: &str,
) -> StartDecision {
    let launch = match planned {
        Ok(l) => l,
        Err(e) => return StartDecision::Attention(e),
    };
    let runner_env = match runner_env {
        Ok(env) => env,
        Err(detail) => return StartDecision::Attention(PlanError::config(detail)),
    };
    if matches!(launch.session, Session::PostLaunch)
        && blocked.contains(&(runner.to_string(), cwd.to_string()))
    {
        return StartDecision::Defer;
    }
    if runner != "fake" {
        if !*real_slot_free {
            return StartDecision::Defer;
        }
        *real_slot_free = false;
    }
    StartDecision::Launch {
        launch: Box::new(launch),
        runner_env,
    }
}

/// Add active grants to a planned launch's native permission surface.
/// Revocation needs no removal pass: every start/resume rebuilds these
/// lists from active grants only. Shell rules use each runner's native
/// form; edit grants use only measured exact path forms (cursor's
/// `Write(<path>)`, claude's `Edit(<path>)`); other runners rely on the
/// auto-answer.
pub fn apply_permits(
    launch: &mut Launch,
    runner: &str,
    permits: &[backlot_model::event::PermitRecord],
) {
    let rules: Vec<&str> = permits
        .iter()
        .filter(|p| {
            p.kind == backlot_model::event::PermitKind::Shell
                && !p.is_counted_or_gated()
                && !p.is_exhausted()
        })
        .map(|p| p.rule.as_str())
        .collect();
    let edits: Vec<&str> = permits
        .iter()
        .filter(|p| {
            p.kind == backlot_model::event::PermitKind::Edit
                && !p.is_counted_or_gated()
                && !p.is_exhausted()
        })
        .map(|p| p.rule.as_str())
        .collect();
    let paths: Vec<&str> = permits
        .iter()
        .filter(|p| {
            p.kind == backlot_model::event::PermitKind::Path
                && !p.is_counted_or_gated()
                && !p.is_exhausted()
        })
        .map(|p| p.rule.as_str())
        .collect();
    if rules.is_empty() && edits.is_empty() && paths.is_empty() {
        return;
    }
    let clean = |r: &str| {
        !r.contains(['(', ')', ',', '*', '?', '[', ']', '{', '}', '\\', '`', '$'])
            && !r.chars().any(char::is_control)
    };
    let native_shell = |r: &&str| clean(r) && !ledger_only_shell(r);
    match runner {
        "devin" => {
            if let Some(Prep::Devin(prep)) = launch.prep.as_mut()
                && !prep.readonly
            {
                for rule in rules.into_iter().filter(native_shell) {
                    prep.allow.push(format!("Exec({rule})"));
                }
            }
        }
        "cmd" => {
            if let Some(Prep::Cmd(prep)) = launch.prep.as_mut()
                && !prep.readonly
            {
                for rule in rules
                    .into_iter()
                    .filter(|r| native_shell(r) && !r.contains(':'))
                {
                    prep.allow.push(format!("Shell({rule}:*)"));
                }
                for path in paths.iter().filter(|p| clean(p)) {
                    let dir = (*path).to_string();
                    if !prep.additional_dirs.contains(&dir) {
                        prep.additional_dirs.push(dir.clone());
                        launch.argv.extend(["--add-dir".into(), dir]);
                    }
                }
            }
        }
        "cursor" => {
            if let Some(Prep::Cursor(prep)) = launch.prep.as_mut()
                && !prep.readonly
            {
                for rule in rules
                    .into_iter()
                    .filter(|r| native_shell(r) && !r.contains(':'))
                {
                    prep.allow.push(format!("Shell({rule})"));
                }
                // cursor's own picker offers `Add Write(<path>) to allowlist?`;
                // that exact measured form is safe for a canonical file path.
                for path in edits.iter().chain(paths.iter()).filter(|p| clean(p)) {
                    prep.allow.push(format!("Write({path})"));
                }
            }
        }
        "agy" => {
            if let Some(Prep::Agy(prep)) = launch.prep.as_mut()
                && !prep.readonly
            {
                for rule in rules.iter().copied().filter(native_shell) {
                    if !prep.allow.iter().any(|existing| existing == rule) {
                        prep.allow.push(rule.to_string());
                    }
                }
            }
        }
        "claude" => {
            if launch.hooks.as_ref().is_some_and(|h| h.readonly) {
                return;
            }
            let Some(at) = launch.argv.iter().position(|a| a == "--allowedTools") else {
                return;
            };
            let Some(value) = launch.argv.get_mut(at + 1) else {
                return;
            };
            for rule in rules.into_iter().filter(native_shell) {
                value.push_str(&format!(",Bash({rule}),Bash({rule} *)"));
            }
            // Claude Code's permission language uses Edit(<path>) for its
            // file-edit tool; exact canonical paths carry no glob suffix.
            for path in edits.iter().chain(paths.iter()).filter(|p| clean(p)) {
                value.push_str(&format!(",Edit({path})"));
            }
        }
        "cline" | "pi" | "omp" => {
            let hook_content = match (runner, launch.prep.as_mut()) {
                ("cline", Some(Prep::Cline(prep))) => Some(&mut prep.hook_content),
                ("pi", Some(Prep::Pi(prep))) if !prep.readonly => Some(&mut prep.hook_content),
                ("omp", Some(Prep::Omp(prep))) if !prep.readonly => Some(&mut prep.hook_content),
                _ => None,
            };
            if let Some(hook_content) = hook_content {
                let mut branch = String::from("\"$worktree\"/*");
                for path in paths.iter().filter(|p| clean(p)) {
                    let trimmed = path.trim_end_matches('/');
                    if trimmed.is_empty() {
                        continue;
                    }
                    let quoted = claude::sh_quote(trimmed);
                    branch.push_str(&format!("|{quoted}|{quoted}/*"));
                }
                if branch != "\"$worktree\"/*" {
                    branch.push(')');
                    *hook_content = hook_content.replace("\"$worktree\"/*)", &branch);
                }
            }
        }
        _ => {}
    }
}

/// The runner's plan for `identity` in `ctx`, or why it cannot run.
pub fn plan(identity: &ActorIdentity, ctx: &LaunchCtx) -> Result<Launch, PlanError> {
    match identity.runner.as_str() {
        "fake" => fake::plan(identity, ctx),
        "claude" => claude::plan(identity, ctx),
        "codex" => codex::plan(identity, ctx),
        "devin" => devin::plan(identity, ctx),
        "opencode" => opencode::plan(identity, ctx),
        "cursor" => cursor::plan(identity, ctx),
        "cmd" => cmd::plan(identity, ctx),
        "cline" => cline::plan(identity, ctx),
        "omp" => omp::plan(identity, ctx),
        "pi" => pi::plan(identity, ctx),
        "agy" => agy::plan(identity, ctx),
        other => Err(PlanError::runner(other, ctx)),
    }
}

/// The session id derivable without the terminal: `fake` from the
/// name. Chosen-at-launch ids (claude, opencode) sit in the terminal's
/// argv — [`session_in_argv`] finds them there; codex and devin ids
/// are found after launch.
pub fn session_id(identity: &ActorIdentity, terminal: &str) -> Option<String> {
    match identity.runner.as_str() {
        "fake" => Some(format!("fake-{terminal}")),
        _ => None,
    }
}

/// The session id a runner chose at launch, read back from a live
/// terminal's argv — how an adopted claude, opencode, cmd, cline or
/// agy role recovers its id without a `role.started` to carry it.
/// The flags are the runner's caps' [`backlot_model::caps::Resume::Argv`];
/// a runner whose resume flag the stage does not read back (devin,
/// cursor) and codex's `resume <id>` subcommand answer `None`.
pub fn session_in_argv(runner: &str, argv: &[String]) -> Option<String> {
    let backlot_model::caps::Resume::Argv(flags) = backlot_model::caps::get(runner)?.resume else {
        return None;
    };
    let at = argv.iter().position(|a| flags.contains(&a.as_str()))?;
    argv.get(at + 1).cloned()
}

/// The studios directory (`<base>/studios`) beside Hollywood's own
/// state directory (`<base>/hollywood`), matching [`crate::store`].
pub(crate) fn hollywood_studios_dir(hdir: &str) -> PathBuf {
    let path = std::path::Path::new(hdir);
    path.parent().unwrap_or(path).join("studios")
}

/// The workspace's `tools/` directory, resolved at build time from
/// this crate's manifest. The fake runner ships with the source.
fn tools_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map(|p| p.join("tools"))
        .unwrap_or_else(|| PathBuf::from("tools"))
}

/// Sixteen bytes of entropy: `/dev/urandom` where it exists, else a
/// hash of time, pid and a counter — uniqueness only, never secrecy.
fn random_16() -> [u8; 16] {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut b = [0u8; 16];
        if std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .is_ok()
        {
            return b;
        }
    }
    fallback_16()
}

fn fallback_16() -> [u8; 16] {
    use std::hash::{Hash, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = || {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            nanos,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
        )
            .hash(&mut h);
        h.finish().to_le_bytes()
    };
    let (a, b) = (seed(), seed());
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a);
    out[8..].copy_from_slice(&b);
    out
}

/// A v4 UUID from `random_16` — no dependency.
fn uuid_v4() -> String {
    let mut b = random_16();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

#[cfg(test)]
mod agy_session_tests;
#[cfg(test)]
mod agy_tests;
#[cfg(test)]
mod argv_tests;
#[cfg(test)]
mod caps_tests;
#[cfg(test)]
mod cargo_pins_tests;
#[cfg(test)]
mod cline_hook_json_tests;
#[cfg(test)]
mod cline_hook_tests;
#[cfg(test)]
mod cline_prep_tests;
#[cfg(test)]
mod cline_session_tests;
#[cfg(test)]
mod cline_tests;
#[cfg(test)]
mod cmd_tests;
#[cfg(test)]
mod compact_effective_tests;
#[cfg(test)]
mod cursor_tests;
#[cfg(test)]
mod decision_tests;
#[cfg(test)]
mod detect_tests;
#[cfg(test)]
mod dialog_tests;
#[cfg(test)]
mod fake_runner_tests;
#[cfg(test)]
mod normalise_tests;
#[cfg(test)]
mod omp_tests;
#[cfg(test)]
mod permit_apply_tests;
#[cfg(test)]
mod pi_guard_bash_hook_tests;
#[cfg(test)]
mod pi_guard_filter_tests;
#[cfg(test)]
mod pi_guard_loop_tests;
#[cfg(test)]
mod pi_guard_result_tests;
#[cfg(test)]
mod pi_guard_tests;
#[cfg(test)]
mod pi_prep_tests;
#[cfg(test)]
mod pi_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod readonly_tests;
#[cfg(test)]
mod resolve_tests;
#[cfg(test)]
mod work_tests;
#[cfg(test)]
mod worktree_auto_tests;
#[cfg(test)]
mod worktree_profile_tests;
