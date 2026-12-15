//! Build the `Pending` for each command: the event plus the file copies
//! destined for the studio directory. Content a command is given is
//! copied under `req/`, `plan/`, `reports/` or `messages/` — the ledger
//! never points into a worktree.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::{default_rework_cap, *};
use backlot_model::follow_up::FollowUpSpec;
use backlot_model::state::StudioState;
use serde::Deserialize;

use crate::args::Cmd;
use crate::cli::{Caller, Env, Fail};
use crate::store::{self, Pending, PendingFile, sanitize};

/// The closure `store::append` calls inside the lock.
pub type PendingBuilder = Box<dyn FnOnce(&StudioState, u64) -> Result<Pending, Fail>>;

fn pending(event: EventKind, by: backlot_model::EventBy, files: Vec<PendingFile>) -> Pending {
    Pending {
        event: NewEvent::new(by, event),
        files,
    }
}

pub(crate) fn must_exist(path: &Path, flag: &str) -> Result<(), Fail> {
    if path.is_file() {
        Ok(())
    } else {
        Err(Fail::usage(format!(
            "{flag}: file not found: {}",
            path.display()
        )))
    }
}

/// The line a role hears when it tries to finish a studio: finishing
/// is the person's alone, and the role's part is to report it ready.
pub(crate) const FINISH_IS_THE_PERSONS_CALL: &str = "finishing the studio is the person's call; say in your report that it is ready, and they finish it from the lot";

/// `priority`, `reopen` and `close` are person-facing commands: the
/// user or the director records them; a working role cannot.
pub(crate) fn person_gate(caller: &Caller) -> Result<(), Fail> {
    match caller.role.as_str() {
        "user" | "director" => Ok(()),
        other => Err(Fail::refused(format!(
            "role '{other}' cannot do this; the user or the director can"
        ))),
    }
}

/// Answering any role's permission prompt is the person's alone (C2B-05):
/// the once-only `approve` path and the scoped `--scope role|studio` path
/// share this strict `user` gate, so no producer or director answers.
pub(crate) fn approval_gate(caller: &Caller) -> Result<(), Fail> {
    if caller.role == "user" {
        Ok(())
    } else {
        Err(Fail::refused(format!(
            "role '{}' cannot answer a permission prompt; only the user can",
            caller.role
        )))
    }
}

/// `seq`-prefixed copy name under a content dir.
pub(crate) fn copy_to(subdir: &str, seq: u64, src: &Path, label: Option<&str>) -> PendingFile {
    let base = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let leaf = match label {
        Some(l) => format!("{seq}-{l}-{}", sanitize(&base)),
        None => format!("{seq}-{}", sanitize(&base)),
    };
    PendingFile {
        src: src.to_path_buf(),
        dest: format!("{subdir}/{leaf}"),
        append: None,
    }
}

/// `backlot studio new --cast [push]`: branch/tag/default-branch protection.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct CastPush {
    #[serde(default)]
    pub(crate) protected_branches: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) protect_tags: Option<bool>,
    #[serde(default)]
    pub(crate) protect_default_branch: Option<bool>,
}

/// `[idle]` in a cast file.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct CastIdle {
    #[serde(default)]
    pub(crate) park_after_s: Option<u32>,
}

/// `backlot studio new --cast` file: role identities and candidates.
#[derive(Debug, Deserialize)]
pub(crate) struct CastFile {
    #[serde(default)]
    pub(crate) mode: Option<StudioMode>,
    #[serde(default)]
    pub(crate) rework_cap: Option<u32>,
    #[serde(default)]
    pub(crate) stall_limit_s: Option<u32>,
    #[serde(default)]
    pub(crate) nudge_after_s: Option<u32>,
    #[serde(default)]
    pub(crate) escalate_after_s: Option<u32>,
    /// S9e: the per-task running budget in seconds; unset means none.
    #[serde(default)]
    pub(crate) task_budget_s: Option<u32>,
    /// S9e: `[limits]` — runner name → maximum live roles in this
    /// studio; a runner with no entry is unlimited.
    #[serde(default)]
    pub(crate) limits: std::collections::BTreeMap<String, u32>,
    /// `[compaction]` — role kind → compaction threshold in tokens;
    /// absent kinds use built-in defaults.
    #[serde(default)]
    pub(crate) compaction: std::collections::BTreeMap<String, u32>,
    /// `[idle]` — automatic fixed-seat parking.
    #[serde(default)]
    pub(crate) idle: CastIdle,
    /// The studio-wide actor cap: at most this many actors live at
    /// once; fixed roles never count.
    #[serde(default)]
    pub(crate) max_actors: Option<u32>,
    pub(crate) producer: ActorIdentity,
    pub(crate) director: ActorIdentity,
    pub(crate) writer: ActorIdentity,
    #[serde(default)]
    pub(crate) supervisor: Option<backlot_model::event::SupervisorConfig>,
    #[serde(default)]
    pub(crate) candidates: Vec<Candidate>,
    #[serde(default)]
    pub(crate) check_env: Vec<String>,
    #[serde(default)]
    pub(crate) checks: Vec<crate::checks::CastCheck>,
    #[serde(default)]
    pub(crate) push: CastPush,
    #[serde(default)]
    pub(crate) design_gate: Option<DesignGate>,
    #[serde(default)]
    pub(crate) check_timeout_s: Option<u64>,
    #[serde(default)]
    pub(crate) verify_auto_allow: bool,
    #[serde(default)]
    pub(crate) readonly_roots: Vec<String>,
    #[serde(default)]
    pub(crate) protected_paths: Vec<String>,
    #[serde(default)]
    pub(crate) evidence_budget_per_req: Option<u32>,
}

/// Read and validate a `--cast` file — the same checks `studio new`
/// runs, shared by `--dry-run` and `hollywood propose studio-new`.
pub(crate) fn read_cast(path: &Path) -> Result<CastFile, Fail> {
    // `-` reads the cast from stdin — how the client's New Studio
    // dialog hands a generated cast to a remote `studio new` without
    // leaving a file on that machine.
    let text = if path == Path::new("-") {
        let mut buf = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut buf)
            .map_err(|e| Fail::usage(format!("--cast -: {e}")))?;
        buf
    } else {
        must_exist(path, "--cast")?;
        fs::read_to_string(path).map_err(|e| Fail::usage(format!("--cast: {e}")))?
    };
    if let Ok(value) = toml::from_str::<toml::Table>(&text) {
        if let Some(table) = value.get("supervisor").and_then(toml::Value::as_table) {
            for key in table.keys() {
                if !matches!(
                    key.as_str(),
                    "runner" | "model" | "effort" | "permission_profile" | "consult_cap" | "review"
                ) {
                    return Err(Fail::usage(format!("unknown supervisor key '{key}'")));
                }
            }
            if let Some(raw) = table.get("review") {
                let s = raw.as_str().ok_or_else(|| {
                    Fail::usage("supervisor.review must be a string (all, high, requested, or off)")
                })?;
                s.parse::<backlot_model::supervise::ReviewMode>()
                    .map_err(Fail::usage)?;
            }
        }
        if let Some(idle) = value.get("idle") {
            let table = idle
                .as_table()
                .ok_or_else(|| Fail::usage("idle must be a table"))?;
            for key in table.keys() {
                if key != "park_after_s" {
                    return Err(Fail::usage(format!("unknown idle key '{key}'")));
                }
            }
            if let Some(raw) = table.get("park_after_s") {
                let n = raw
                    .as_integer()
                    .ok_or_else(|| Fail::usage("idle.park_after_s must be an integer"))?;
                if !(n == 0
                    || u32::try_from(n)
                        .ok()
                        .is_some_and(backlot_model::park::validate_park_after_s))
                {
                    return Err(Fail::usage(format!(
                        "idle.park_after_s must be 0 or between {} and {} (got {n})",
                        backlot_model::park::MIN_PARK_AFTER_S,
                        backlot_model::park::MAX_PARK_AFTER_S
                    )));
                }
            }
        }
        if let Some(comp) = value.get("compaction") {
            let table = comp
                .as_table()
                .ok_or_else(|| Fail::usage("compaction must be a table"))?;
            for (key, val) in table {
                if !backlot_model::compaction::is_valid_role_kind(key) {
                    return Err(Fail::usage(
                        backlot_model::Refusal::CastBadCompactionKind { kind: key.clone() }
                            .to_string(),
                    ));
                }
                let raw = val.as_integer().ok_or_else(|| {
                    Fail::usage(format!(
                        "compaction.{key} must be an integer between {} and {}",
                        backlot_model::compaction::MIN_COMPACT_TOKENS,
                        backlot_model::compaction::MAX_COMPACT_TOKENS
                    ))
                })?;
                if !u32::try_from(raw)
                    .ok()
                    .is_some_and(backlot_model::compaction::validate_tokens)
                {
                    return Err(Fail::usage(format!(
                        "compaction.{key} must be between {} and {} (got {raw})",
                        backlot_model::compaction::MIN_COMPACT_TOKENS,
                        backlot_model::compaction::MAX_COMPACT_TOKENS
                    )));
                }
            }
        }
    }
    let mut cast: CastFile = toml::from_str(&text)
        .map_err(|e| Fail::usage(format!("--cast {}: {e}", path.display())))?;
    backlot_model::compaction::validate_map(&cast.compaction)
        .map_err(|e| Fail::usage(e.to_string()))?;
    if let Some(seconds) = cast.idle.park_after_s
        && !backlot_model::park::validate_park_after_s(seconds)
    {
        return Err(Fail::usage(
            backlot_model::Refusal::CastBadParkAfter { seconds }.to_string(),
        ));
    }
    // Zero stalls every waiting screen at once — the limit needs a
    // real number like every other cast value.
    if cast.stall_limit_s == Some(0) {
        return Err(Fail::usage("stall_limit_s must be at least 1"));
    }
    // A zero delay nudges or escalates on the same tick it measures.
    if cast.nudge_after_s == Some(0) {
        return Err(Fail::usage("nudge_after_s must be at least 1"));
    }
    if cast.escalate_after_s == Some(0) {
        return Err(Fail::usage("escalate_after_s must be at least 1"));
    }
    // A zero budget flags every cast the tick it lands.
    if cast.task_budget_s == Some(0) {
        return Err(Fail::usage("task_budget_s must be at least 1"));
    }
    if !backlot_model::cast::validate_check_timeout_s(cast.check_timeout_s) {
        return Err(Fail::usage("check_timeout_s must be between 1 and 3600"));
    }
    cast.readonly_roots = cast
        .readonly_roots
        .iter()
        .map(|r| {
            backlot_model::cast::validate_readonly_root(r).map_err(|e| Fail::usage(e.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    backlot_model::cast::validate_readonly_roots(&cast.readonly_roots)
        .map_err(|e| Fail::usage(e.to_string()))?;
    backlot_model::protected_paths::validate_protected_paths(&cast.protected_paths)
        .map_err(|e| Fail::usage(e.to_string()))?;
    if cast.evidence_budget_per_req == Some(0) {
        return Err(Fail::usage("evidence_budget_per_req must be at least 1"));
    }
    // A zero cap seats nobody — a runner is either limited by a real
    // number or absent and unlimited.
    if let Some((runner, _)) = cast.limits.iter().find(|(_, cap)| **cap == 0) {
        return Err(Fail::usage(format!("limits.{runner} must be at least 1")));
    }
    // The studio-wide actor cap is a real number too: a studio with no
    // actor slot can never cast.
    if cast.max_actors == Some(0) {
        return Err(Fail::usage("max_actors must be at least 1"));
    }
    if cast.supervisor.as_ref().is_some_and(|s| s.consult_cap == 0) {
        return Err(Fail::usage("supervisor.consult_cap must be at least 1"));
    }
    // The effort rule is the runner's caps: required (with its
    // levels), accepted-and-ignored, or absent. A level set on a
    // runner with no setting would lie in the ledger, so it is
    // refused; an optional one is carried but the adapter emits no
    // flag.
    let roles = [
        ("producer", &cast.producer.runner, &cast.producer.effort),
        ("director", &cast.director.runner, &cast.director.effort),
        ("writer", &cast.writer.runner, &cast.writer.effort),
    ];
    for (who, runner, effort) in roles
        .into_iter()
        .chain(
            cast.supervisor
                .iter()
                .map(|s| ("supervisor", &s.actor.runner, &s.actor.effort)),
        )
        .chain(
            cast.candidates
                .iter()
                .map(|c| (c.name.as_str(), &c.runner, &c.effort)),
        )
    {
        if let Err(problem) = backlot_model::caps::check_effort(runner, effort.as_deref()) {
            return Err(Fail::usage(format!(
                "{who}: {}",
                backlot_model::caps::effort_message(runner, problem)
            )));
        }
    }
    // The producer and the director are always wanted: they keep
    // their slots for the studio's whole run. A cap under their
    // count seats no fixed role, and a cap at their count while the
    // writer or a candidate shares the runner leaves everyone else
    // waiting for a slot forever — refuse both at `studio new`.
    for (runner, cap) in &cast.limits {
        let fixed = [&cast.producer, &cast.director]
            .into_iter()
            .filter(|a| a.runner == *runner)
            .count() as u32;
        if *cap < fixed {
            return Err(Fail::usage(format!(
                "limits.{runner} = {cap} leaves a fixed role unseated: \
                 the producer and the director stay live on {runner}"
            )));
        }
        let someone_waits = cast.writer.runner == *runner
            || cast
                .supervisor
                .as_ref()
                .is_some_and(|s| s.actor.runner == *runner)
            || cast.candidates.iter().any(|c| c.runner == *runner);
        if *cap == fixed && someone_waits {
            return Err(Fail::usage(format!(
                "limits.{runner} = {cap} leaves no slot for the writer, the supervisor or an actor: \
                 the producer and the director stay live on {runner}"
            )));
        }
    }
    if let Some(branches) = &cast.push.protected_branches
        && branches.iter().any(|b| b.trim().is_empty())
    {
        return Err(Fail::usage(
            "push.protected_branches cannot contain an empty pattern",
        ));
    }
    Ok(cast)
}

/// Build `PushPolicy` from `[push]` in `cast.toml` plus remotes probed from `repo`/`members`.
pub(crate) fn build_push_policy(
    cast_push: &CastPush,
    repo: &str,
    members: &[String],
    no_git: bool,
) -> PushPolicy {
    let mut policy = PushPolicy::default();
    if let Some(branches) = &cast_push.protected_branches {
        policy.protected_branches = branches.clone();
    }
    if let Some(tags) = cast_push.protect_tags {
        policy.protect_tags = tags;
    }
    if let Some(def) = cast_push.protect_default_branch {
        policy.protect_default_branch = def;
    }
    policy.remotes = crate::guard_git::probe_remotes(repo, members, no_git);
    policy
}

/// Every runner the cast names — the three fixed roles and each
/// candidate — deduped for the launch-PATH check and write.
pub(crate) fn cast_runners(cast: &CastFile) -> std::collections::BTreeSet<String> {
    [
        &cast.producer.runner,
        &cast.director.runner,
        &cast.writer.runner,
    ]
    .into_iter()
    .chain(cast.supervisor.iter().map(|s| &s.actor.runner))
    .chain(cast.candidates.iter().map(|c| &c.runner))
    .cloned()
    .collect()
}

/// Validate a `--cast` file for the client's New Studio dialog —
/// the same checks `studio new` runs, with the failure's text.
pub fn validate_cast_file(path: &Path) -> Result<(), String> {
    read_cast(path)
        .map(|_| ())
        .map_err(|e| e.message().to_string())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path, flag: &str) -> Result<T, Fail> {
    must_exist(path, flag)?;
    let text = fs::read_to_string(path).map_err(|e| Fail::usage(format!("{flag}: {e}")))?;
    serde_json::from_str(&text).map_err(|e| Fail::usage(format!("{flag} {}: {e}", path.display())))
}

/// `--findings` from a file: reader-first folds an unrecognized cause into
/// `Cause::Unknown`, but a write may not emit it — reject it here so the
/// role hears the misspelling at once instead of the cause silently dying.
fn read_findings(path: &Path, flag: &str) -> Result<Vec<Finding>, Fail> {
    let findings: Vec<Finding> = read_json(path, flag)?;
    match findings.iter().find(|f| f.cause == Cause::Unknown) {
        Some(f) => Err(Fail::usage(format!(
            "{flag}: finding '{}' has an unknown cause; use one of the ledger causes",
            f.id
        ))),
        None => Ok(findings),
    }
}

/// Report goes director → producer → user (design.md flow).
fn report_to(role: &str) -> Result<String, Fail> {
    match role {
        "director" => Ok("producer".into()),
        "producer" => Ok("user".into()),
        other => Err(Fail::usage(format!(
            "role '{other}' has no report target; reports flow director → producer → user"
        ))),
    }
}

/// The path a materialized source names — `Text` and `Stdin` only
/// exist between `parse` and `cli::run`'s materialization, never at
/// build time (G2).
fn source_file(source: &crate::args::TextSource) -> Result<PathBuf, Fail> {
    match source {
        crate::args::TextSource::File(path) => Ok(path.clone()),
        _ => Err(Fail::refused("internal: unresolved message source")),
    }
}

/// Build a `tell` event, validating `--ask`/`--note` flags and running the
/// studio-role question guard when `guard` is enabled.
pub(crate) fn tell_cmd(
    caller: &Caller,
    role: &str,
    file: PathBuf,
    ask: bool,
    note: bool,
    answer: Option<u64>,
    guard: bool,
) -> Result<PendingBuilder, Fail> {
    if ask && note {
        return Err(Fail::usage("pick at most one of --ask and --note"));
    }
    if ask && role != "user" {
        return Err(Fail::usage("--ask only applies to tell user"));
    }
    if note && role != "user" {
        return Err(Fail::usage("--note only applies to tell user"));
    }
    if answer.is_some() && (ask || note) {
        return Err(Fail::usage(
            "--answer does not combine with --ask or --note",
        ));
    }
    if let Some(target) = answer {
        if caller.role != "supervisor" {
            return Err(Fail::usage("only the supervisor may use --answer"));
        }
        must_exist(&file, "--file")?;
        let by = caller.by();
        let to = role.to_string();
        return Ok(Box::new(move |state, seq| {
            let consult = state
                .messages
                .iter()
                .find(|m| {
                    m.seq == target
                        && m.to == "supervisor"
                        && m.purpose.as_deref() == Some("consult")
                })
                .ok_or_else(|| Fail::usage(format!("no unanswered consult #{target}")))?;
            let expected = backlot_model::wanted::consult_target(consult);
            if expected != to {
                return Err(Fail::usage(format!(
                    "consult #{target} belongs to {expected}; answer {expected} instead",
                )));
            }
            if backlot_model::wanted::consult_answered(state, target) {
                return Err(Fail::usage(format!(
                    "consult #{target} is already answered"
                )));
            }
            let pf = copy_to("messages", seq, &file, None);
            Ok(pending(
                EventKind::MessageQueued {
                    to,
                    file: Some(pf.dest.clone()),
                    purpose: Some("consult-answer".into()),
                    source_seq: Some(target),
                    about: None,
                    for_role: None,
                    prompt: None,
                },
                by,
                vec![pf],
            ))
        }));
    }
    if role == "supervisor" {
        if caller.role == "supervisor" {
            return Err(Fail::usage("the supervisor may not consult itself"));
        }
        if let Some(own) = backlot_model::state::actor_task(&caller.role) {
            if caller.task.as_deref() != Some(own) {
                return Err(Fail::usage(
                    "an actor consults the supervisor only with --task naming its own task",
                ));
            }
        } else if !matches!(
            caller.role.as_str(),
            "user" | "producer" | "director" | "writer"
        ) {
            return Err(Fail::usage(format!(
                "role '{}' cannot consult the supervisor",
                caller.role
            )));
        }
        must_exist(&file, "--file")?;
        let by = caller.by();
        return Ok(Box::new(move |state, seq| {
            if let Some(own) = backlot_model::state::actor_task(&by.role) {
                let cap = state
                    .studio
                    .as_ref()
                    .and_then(|s| s.roles.supervisor.as_ref())
                    .map_or_else(backlot_model::event::default_consult_cap, |s| s.consult_cap);
                let used = state
                    .messages
                    .iter()
                    .filter(|m| {
                        m.to == "supervisor"
                            && m.purpose.as_deref() == Some("consult")
                            && backlot_model::state::actor_task(&m.from) == Some(own)
                    })
                    .count() as u32;
                if used >= cap {
                    return Err(Fail::usage(format!(
                        "task {own} has reached its consult cap ({cap}); ask the director"
                    )));
                }
            }
            let pf = copy_to("messages", seq, &file, None);
            Ok(pending(
                EventKind::MessageQueued {
                    to: "supervisor".into(),
                    file: Some(pf.dest.clone()),
                    purpose: Some("consult".into()),
                    source_seq: None,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
                by,
                vec![pf],
            ))
        }));
    }
    must_exist(&file, "--file")?;
    if guard && role == "user" && !ask && !note {
        crate::tell_guard::check_tell_user(caller, &file)?;
    }
    message_cmd(
        caller.by(),
        file,
        role.to_string(),
        if ask { Some("ask") } else { None },
    )
}

/// A role-to-role message with its body copied into `messages/`.
/// `purpose` tags the two command-sent messages the stage acts on:
/// `plan` (writer wanted) and `dispatch` (writer released).
fn message_cmd(
    by: EventBy,
    file: PathBuf,
    to: String,
    purpose: Option<&'static str>,
) -> Result<PendingBuilder, Fail> {
    must_exist(&file, "--file")?;
    Ok(Box::new(move |_, seq| {
        let pf = copy_to("messages", seq, &file, None);
        Ok(pending(
            EventKind::MessageQueued {
                to,
                file: Some(pf.dest.clone()),
                purpose: purpose.map(String::from),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
            by,
            vec![pf],
        ))
    }))
}

/// `ask --prompt`: advice on the target role's currently open permission
/// prompt. The attention seq is resolved inside the append lock, so the
/// event always names the prompt the writer saw.
pub(crate) fn ask_prompt_cmd(
    by: EventBy,
    caller_role: &str,
    role: String,
    advise: ApprovalDecision,
    why: String,
) -> Result<PendingBuilder, Fail> {
    if caller_role == role {
        return Err(Fail::refused(format!(
            "role '{role}' cannot advise its own permission prompt"
        )));
    }
    Ok(Box::new(move |state, _| {
        let attention = state
            .open_attention()
            .find(|a| a.role == role && a.reason == PERMISSION_PROMPT)
            .ok_or_else(|| Fail::refused(format!("role '{role}' has no open permission prompt")))?;
        Ok(pending(
            EventKind::MessageQueued {
                to: "user".into(),
                file: None,
                purpose: Some("ask".into()),
                source_seq: None,
                about: None,
                for_role: None,
                prompt: Some(PromptAdvice {
                    role: role.clone(),
                    attention: attention.seq,
                    advise,
                    why: why.clone(),
                }),
            },
            by,
            Vec::new(),
        ))
    }))
}

/// `studio new --ask`: the person's first message to the producer —
/// exactly what `backlot tell producer --as user` records, so the
/// stage delivers it by the same rules. `by` is the studio-new
/// caller (`user` by default).
pub(crate) fn ask_cmd(by: EventBy, file: PathBuf) -> Result<PendingBuilder, Fail> {
    must_exist(&file, "--ask-file")?;
    Ok(Box::new(move |_, seq| {
        let pf = copy_to("messages", seq, &file, None);
        Ok(pending(
            EventKind::MessageQueued {
                to: "producer".into(),
                file: Some(pf.dest.clone()),
                purpose: None,
                source_seq: None,
                about: None,
                for_role: None,
                prompt: None,
            },
            by,
            vec![pf],
        ))
    }))
}

/// Validate `Cmd::StudioNew` and, when `--member` or `--new-repo` are present,
/// materialize `studios/<studio>/workspace/` under an uncommitted rollback guard.
pub(crate) fn build_studio_new(
    caller: &Caller,
    cmd: Cmd,
    env: &Env,
    base: &Path,
) -> Result<
    (
        PendingBuilder,
        Option<crate::members_ops::MaterializedWorkspace>,
    ),
    Fail,
> {
    let Cmd::StudioNew {
        title,
        repo,
        cast_file,
        dry_run,
        interactive,
        mode,
        kind,
        init,
        no_git,
        members,
        new_repos,
        ask: _,
        machine,
        install: _,
    } = cmd
    else {
        unreachable!("build_studio_new only handles Cmd::StudioNew");
    };
    debug_assert!(!dry_run, "dry-run is answered in cli::run");
    debug_assert!(!interactive, "--interactive is answered by the wizard");
    // `hollywood` names the overseer's ledger beside `studios/` —
    // a studio can never take it (D13).
    if caller.studio == backlot_model::hollywood::HOLLYWOOD {
        return Err(Fail::refused(
            "the name 'hollywood' is reserved for the overseer",
        ));
    }
    if machine.is_some() && caller.studio == crate::workareas::RESERVED_MACHINE_STUDIO {
        return Err(Fail::refused(
            "studio name 'bin' is reserved for machine studios (shared binary dir .../remote/bin)",
        ));
    }
    let has_members = !members.is_empty() || !new_repos.is_empty();
    let cast = read_cast(&cast_file.expect("non-interactive parses require --cast"))?;
    let (check_env, checks) =
        crate::checks::declarations(&cast.check_env, &cast.checks, cast.check_timeout_s)?;
    crate::guard::validate_cast_readonly_roots(&cast.readonly_roots, Some(base), env)
        .map_err(Fail::refused)?;
    if has_members && !checks.is_empty() {
        return Err(Fail::refused(
            "[[checks]] need a single git repository — a workspace or no-git studio cannot run them",
        ));
    }
    if has_members
        && crate::store::studio_dir(base, &caller.studio)
            .join("events.jsonl")
            .is_file()
    {
        return Err(Fail::refused(format!(
            "a studio named '{}' already exists",
            caller.studio
        )));
    }
    let check_runners_fn = || -> Result<(), Fail> {
        // A machine studio runs on that machine, never on the hub, so
        // skip hub runner probing and `[runner_env]` writes.
        if machine.is_some() {
            return Ok(());
        }
        let scope = crate::runners::detect::scope(env);
        let mut stderr = std::io::stderr();
        crate::wizard_paths::ensure_runner_paths(
            base,
            &cast_runners(&cast),
            env,
            &mut |runner| crate::runners::detect::find(runner, &scope),
            &mut stderr,
        )
    };
    let mut guard = None;
    let (repo, binding) = if has_members {
        check_runners_fn()?;
        let canon_members = crate::members::canonicalize_members(&members)?;
        let g = crate::members_ops::materialize(
            base,
            &caller.studio,
            &canon_members,
            &new_repos,
            &mut crate::gitcmd::real_git,
        )?;
        let ws = crate::args_studio::canonical_repo(
            &crate::members::workspace_dir(base, &caller.studio).to_string_lossy(),
        );
        guard = Some(g);
        let binding = crate::paths::check(&ws, false, false)?;
        (ws, binding)
    } else {
        let repo = crate::args_studio::canonical_repo(
            &repo.expect("non-interactive parses require --repo"),
        );
        let binding = match std::path::Path::new(&repo).is_dir() {
            true => crate::paths::check(&repo, init, no_git)?,
            false => crate::paths::Binding::default(),
        };
        check_runners_fn()?;
        (repo, binding)
    };
    crate::paths::initialize(&repo, &binding.members, binding.no_git, init)?;
    let members = binding.members.clone();
    let push = build_push_policy(&cast.push, &repo, &members, binding.no_git);
    let by = caller.by();
    let builder: PendingBuilder = Box::new(move |_, _| {
        Ok(pending(
            EventKind::StudioCreated {
                title: title.expect("non-interactive parses require --title"),
                repo,
                members,
                no_git: binding.no_git,
                // `--mode` on the command line wins over the cast file's
                // `mode`; both default to standard.
                mode: mode.or(cast.mode).unwrap_or_default(),
                studio_kind: kind,
                roles: Box::new(RoleConfigs {
                    producer: cast.producer,
                    director: cast.director,
                    writer: cast.writer,
                    supervisor: cast.supervisor,
                }),
                candidates: cast.candidates,
                rework_cap: cast.rework_cap.unwrap_or_else(default_rework_cap),
                stall_limit_s: cast.stall_limit_s.unwrap_or_else(default_stall_limit_s),
                nudge_after_s: cast.nudge_after_s.unwrap_or_else(default_nudge_after_s),
                escalate_after_s: cast
                    .escalate_after_s
                    .unwrap_or_else(default_escalate_after_s),
                check_env,
                checks,
                task_budget_s: cast.task_budget_s,
                limits: cast.limits,
                compaction: cast.compaction,
                park_after_s: cast
                    .idle
                    .park_after_s
                    .unwrap_or_else(backlot_model::park::default_park_after_s),
                max_actors: cast.max_actors.unwrap_or_else(default_max_actors),
                push,
                design_gate: cast
                    .design_gate
                    .unwrap_or_else(DesignGate::default_for_new_studio),
                check_timeout_s: cast.check_timeout_s,
                verify_auto_allow: cast.verify_auto_allow,
                readonly_roots: cast.readonly_roots,
                machine,
            },
            by,
            Vec::new(),
        ))
    });
    Ok((builder, guard))
}

fn lint_acceptance_file(path: &Path) -> Result<(), Fail> {
    let text = fs::read_to_string(path).map_err(|e| {
        Fail::usage(format!(
            "cannot read acceptance file '{}': {e}",
            path.display()
        ))
    })?;
    let violations = backlot_model::acceptance_lint::lint_acceptance_text(&text);
    if !violations.is_empty() {
        return Err(Fail::refused(
            backlot_model::acceptance_lint::format_lint_error(&violations),
        ));
    }
    Ok(())
}

/// Optional task-level policy flags recorded via `task.policy` alongside `task.created`.
#[derive(Debug, Clone, Default)]
pub(crate) struct TaskPolicyInput {
    pub(crate) protect_paths: Vec<String>,
    pub(crate) evidence_policy: backlot_model::event::EvidencePolicy,
    pub(crate) preflight_check: Option<String>,
    pub(crate) required_artifacts: Vec<String>,
}

impl TaskPolicyInput {
    pub(crate) fn is_empty(&self) -> bool {
        self.protect_paths.is_empty()
            && self.evidence_policy.is_none()
            && self.preflight_check.is_none()
            && self.required_artifacts.is_empty()
    }
}

/// Atomically append `task.created` (and `task.supervised` / `task.policy`
/// when requested) for local CLI and machine-role execution.
pub(crate) fn append_task_new(
    dir: &Path,
    caller: &Caller,
    title: String,
    task_kind: String,
    acceptance_file: PathBuf,
    depends_on: Vec<String>,
    supervised: bool,
) -> Result<Vec<backlot_model::event::Event>, Fail> {
    append_task_new_with_policy(
        dir,
        caller,
        title,
        task_kind,
        acceptance_file,
        depends_on,
        supervised,
        TaskPolicyInput::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn append_task_new_with_policy(
    dir: &Path,
    caller: &Caller,
    title: String,
    task_kind: String,
    acceptance_file: PathBuf,
    depends_on: Vec<String>,
    supervised: bool,
    policy: TaskPolicyInput,
) -> Result<Vec<backlot_model::event::Event>, Fail> {
    must_exist(&acceptance_file, "--acceptance-file")?;
    lint_acceptance_file(&acceptance_file)?;
    backlot_model::protected_paths::validate_protected_paths(&policy.protect_paths)
        .map_err(|e| Fail::usage(e.to_string()))?;
    let by = caller.by();
    store::append_many(dir, move |state, seq| {
        let id = format!("t{}", state.tasks.len() + 1);
        let pf = copy_to(
            "plan",
            seq,
            &acceptance_file,
            Some(&format!("{id}-acceptance")),
        );
        let mut out = vec![pending(
            EventKind::TaskCreated {
                task: id.clone(),
                title,
                task_kind,
                requirement_version: state.requirement_version,
                acceptance: pf.dest.clone(),
                dependencies: depends_on,
                follow_up_for: None,
            },
            by.clone(),
            vec![pf],
        )];
        if supervised {
            out.push(pending(
                EventKind::TaskSupervised { task: id.clone() },
                by.clone(),
                Vec::new(),
            ));
        }
        if !policy.is_empty() {
            out.push(pending(
                EventKind::TaskPolicy {
                    task: id,
                    protect_paths: policy.protect_paths,
                    evidence_policy: policy.evidence_policy,
                    preflight_check: policy.preflight_check,
                    required_artifacts: policy.required_artifacts,
                },
                by,
                Vec::new(),
            ));
        }
        Ok(out)
    })
    .map_err(Fail::from)
}

/// Verify `--evidence` paths against the task's `evidence_policy` (`vcs` or
/// `artifact`) and atomically append `task.delivered` + optional `delivery.evidence`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_deliver(
    dir: &Path,
    caller: &Caller,
    commits: Option<String>,
    report: PathBuf,
    checks: Vec<Check>,
    usage: Option<backlot_model::event::Usage>,
    evidence: Vec<PathBuf>,
) -> Result<Vec<backlot_model::event::Event>, Fail> {
    use backlot_model::event::{ArtifactKind, EvidencePolicy};

    must_exist(&report, "--report")?;
    let task = caller.task.clone().unwrap_or_default();
    let state = crate::cli::load(dir)?;
    let t = state
        .tasks
        .get(&task)
        .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
    let cfg = state
        .studio
        .as_ref()
        .ok_or_else(|| Fail::refused("no studio"))?;
    let policy = t.evidence_policy;
    if policy != EvidencePolicy::None && evidence.is_empty() {
        return Err(Fail::refused(format!(
            "task '{task}' requires --evidence <path> (evidence_policy={policy})"
        )));
    }

    let work_area = crate::workareas::role_dir(dir, &cfg.repo, &caller.role, cfg.no_git);
    let canon_work = crate::permit_cmd::deepest_canonical(&work_area);
    let mut evidence_paths = Vec::new();
    let mut evidence_artifacts = Vec::new();

    if !evidence.is_empty() {
        let tip = commits
            .as_deref()
            .and_then(|spec| {
                let s = spec.trim();
                if s.is_empty() {
                    None
                } else {
                    Some(s.rsplit("..").next().unwrap_or(s).trim().to_string())
                }
            })
            .unwrap_or_else(|| "HEAD".to_string());

        for raw in &evidence {
            let abs = if raw.is_absolute() {
                raw.clone()
            } else if work_area.join(raw).exists() {
                work_area.join(raw)
            } else {
                raw.clone()
            };
            if !abs.exists() {
                return Err(Fail::refused(format!(
                    "evidence path '{}' does not exist",
                    raw.display()
                )));
            }
            let canon_abs = crate::permit_cmd::deepest_canonical(&abs);
            let rel_str = canon_abs
                .strip_prefix(&canon_work)
                .ok()
                .map(|r| backlot_model::protected_paths::normalize_rel_path(&r.to_string_lossy()))
                .unwrap_or_else(|| {
                    backlot_model::protected_paths::normalize_rel_path(&raw.to_string_lossy())
                });

            match policy {
                EvidencePolicy::Vcs => {
                    if cfg.no_git {
                        return Err(Fail::refused(
                            "evidence_policy=vcs cannot be verified in a no-git studio",
                        ));
                    }
                    if !canon_abs.starts_with(&canon_work) || rel_str.is_empty() {
                        return Err(Fail::refused(format!(
                            "evidence path '{}' must live inside the task worktree for evidence_policy=vcs",
                            raw.display()
                        )));
                    }
                    let wt_str = work_area.to_string_lossy();
                    let committed = if abs.is_dir() {
                        let out = crate::gitcmd::real_git(
                            &["ls-tree", "-r", "--name-only", &tip, "--", &rel_str],
                            &wt_str,
                        );
                        out.code == 0 && !out.stdout.trim().is_empty()
                    } else {
                        let spec = format!("{tip}:{rel_str}");
                        let out = crate::gitcmd::real_git(&["cat-file", "-e", &spec], &wt_str);
                        out.code == 0
                    };
                    if !committed {
                        return Err(Fail::refused(format!(
                            "evidence path '{rel_str}' is not committed in git at '{tip}'; commit it before delivering"
                        )));
                    }
                    evidence_paths.push(rel_str);
                }
                EvidencePolicy::Artifact => {
                    if abs.is_dir() {
                        let mut files = Vec::new();
                        collect_regular_files(&abs, &mut files)?;
                        files.sort();
                        if files.is_empty() {
                            return Err(Fail::refused(format!(
                                "evidence directory '{}' contains no files to freeze",
                                raw.display()
                            )));
                        }
                        for f in files {
                            let rec = crate::artifact::freeze_file_into_studio(
                                dir,
                                caller,
                                &f,
                                ArtifactKind::Evidence,
                                None,
                                Some(task.clone()),
                                Some(format!("delivery evidence for {task}")),
                            )?;
                            evidence_artifacts.push(rec.id);
                        }
                    } else {
                        let rec = crate::artifact::freeze_file_into_studio(
                            dir,
                            caller,
                            &abs,
                            ArtifactKind::Evidence,
                            None,
                            Some(task.clone()),
                            Some(format!("delivery evidence for {task}")),
                        )?;
                        evidence_artifacts.push(rec.id);
                    }
                    evidence_paths.push(rel_str);
                }
                EvidencePolicy::None => {
                    evidence_paths.push(rel_str);
                }
            }
        }
    }

    let by = caller.by();
    store::append_many(dir, move |state, seq| {
        let t = state
            .tasks
            .get(&task)
            .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
        let cast = t
            .cast
            .clone()
            .ok_or_else(|| Fail::refused(format!("task '{task}' has no cast")))?;
        let delivery_n = t.deliveries.len() as u32 + 1;
        let mut pf = copy_to(
            "reports",
            seq,
            &report,
            Some(&format!("{task}-d{delivery_n}")),
        );
        pf.append = crate::checks::failing_section(state);
        let mut out = vec![pending(
            EventKind::TaskDelivered {
                task: task.clone(),
                delivery: delivery_n,
                actor: cast.actor,
                commits: commits.unwrap_or_default(),
                report: pf.dest.clone(),
                requirement_version: t.requirement_version,
                checks,
                usage,
            },
            by.clone(),
            vec![pf],
        )];
        if !evidence_artifacts.is_empty() || !evidence_paths.is_empty() {
            out.push(pending(
                EventKind::DeliveryEvidence {
                    task,
                    delivery: delivery_n,
                    evidence_artifacts,
                    evidence_paths,
                },
                by,
                Vec::new(),
            ));
        }
        Ok(out)
    })
    .map_err(Fail::from)
}

fn collect_regular_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), Fail> {
    let entries = fs::read_dir(dir)
        .map_err(|e| Fail::refused(format!("read_dir '{}': {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| Fail::refused(format!("read_dir entry: {e}")))?;
        let p = entry.path();
        let meta = fs::metadata(&p)
            .map_err(|e| Fail::refused(format!("metadata '{}': {e}", p.display())))?;
        if meta.is_dir() {
            collect_regular_files(&p, out)?;
        } else if meta.is_file() {
            out.push(p);
        }
    }
    Ok(())
}

/// Read `--follow-ups`: a non-empty JSON array of `FollowUpSpec`s. An explicit
/// `[]` is a usage error, never an empty payload.
fn read_follow_ups(path: &Path, flag: &str) -> Result<Vec<FollowUpSpec>, Fail> {
    let items: Vec<FollowUpSpec> = read_json(path, flag)?;
    if items.is_empty() {
        return Err(Fail::usage(format!(
            "{flag}: array is empty; provide 1 to 3 low-severity items or omit {flag}"
        )));
    }
    Ok(items)
}

/// Append `task.reviewed` and, on an unsupervised final accept with recorded
/// follow-ups, the atomic `-fu<n>` spawn — one batch for local CLI and machine
/// role execution.
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_review(
    dir: &Path,
    caller: &Caller,
    delivery: u32,
    verdict: Verdict,
    conclusion: String,
    findings: Option<&Path>,
    upstream_changes: Option<&Path>,
    follow_ups: Option<&Path>,
) -> Result<Vec<backlot_model::event::Event>, Fail> {
    let findings_data: Vec<Finding> = match findings {
        Some(f) => read_findings(f, "--findings")?,
        None => Vec::new(),
    };
    let upstream_data: Vec<UpstreamChange> = match upstream_changes {
        Some(f) => read_json(f, "--upstream-changes")?,
        None => Vec::new(),
    };
    let follow_ups_data = match follow_ups {
        Some(f) => read_follow_ups(f, "--follow-ups")?,
        None => Vec::new(),
    };
    let task = caller.task.clone().unwrap_or_default();
    let reviewer = caller.role.clone();
    let by = caller.by();
    let findings = findings.map(Path::to_path_buf);
    let upstream_changes = upstream_changes.map(Path::to_path_buf);
    let follow_ups = follow_ups.map(Path::to_path_buf);
    let mut keep = None;
    store::append_many(dir, |state, seq| {
        let mut files = Vec::new();
        if let Some(f) = &findings {
            files.push(copy_to("reports", seq, f, Some("findings")));
        }
        if let Some(f) = &upstream_changes {
            files.push(copy_to("reports", seq, f, Some("upstream")));
        }
        if let Some(f) = &follow_ups {
            files.push(copy_to("reports", seq, f, Some("follow-ups")));
        }
        let supervised =
            backlot_model::supervise::review_should_supervise(state, &task, delivery, verdict);
        let mut out = vec![pending(
            EventKind::TaskReviewed {
                task: task.clone(),
                delivery,
                reviewer: reviewer.clone(),
                verdict,
                conclusion: conclusion.clone(),
                findings: findings_data.clone(),
                upstream_changes: upstream_data.clone(),
                follow_ups: follow_ups_data.clone(),
                supervised,
            },
            by.clone(),
            files,
        )];
        if verdict == Verdict::Accepted
            && !supervised
            && !follow_ups_data.is_empty()
            && let Some(bt) = state.tasks.get(&task)
        {
            let create_seq = seq + out.len() as u64;
            crate::follow_up_spawn::spawn(
                &mut keep,
                &mut out,
                state,
                bt,
                &follow_ups_data,
                create_seq,
            )?;
        }
        Ok(out)
    })
    .map_err(Fail::from)
}

/// Append `supervision.verdict` and, on a passing audit whose build task still
/// awaits exactly this review, the merged director + audit `-fu<n>` spawn.
pub(crate) fn append_verdict(
    dir: &Path,
    caller: &Caller,
    verdict: backlot_model::supervise::AuditVerdict,
    report: &Path,
    findings: Option<&Path>,
    follow_ups: Option<&Path>,
    usage: Option<backlot_model::event::Usage>,
) -> Result<Vec<backlot_model::event::Event>, Fail> {
    must_exist(report, "--report")?;
    if verdict == backlot_model::supervise::AuditVerdict::Pass {
        let body =
            fs::read_to_string(report).map_err(|e| Fail::refused(format!("--report: {e}")))?;
        if let Some(refusal) = backlot_model::validate::audit_pass_report_refusal(&body) {
            return Err(Fail::refused(refusal.to_string()));
        }
    }
    let findings_data: Vec<Finding> = match findings {
        Some(f) => read_findings(f, "--findings")?,
        None => Vec::new(),
    };
    let follow_ups_data = match follow_ups {
        Some(f) => read_follow_ups(f, "--follow-ups")?,
        None => Vec::new(),
    };
    let task = caller.task.clone().unwrap_or_default();
    let by = caller.by();
    let report = report.to_path_buf();
    let findings = findings.map(Path::to_path_buf);
    let follow_ups = follow_ups.map(Path::to_path_buf);
    let mut keep = None;
    store::append_many(dir, |state, seq| {
        let t = state
            .tasks
            .get(&task)
            .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
        if t.audit_for.is_none() {
            return Err(Fail::refused(format!(
                "task '{task}' is not a supervision audit task"
            )));
        }
        let mut files = vec![copy_to(
            "reports",
            seq,
            &report,
            Some(&format!("{task}-verdict")),
        )];
        if let Some(f) = &findings {
            files.push(copy_to(
                "reports",
                seq,
                f,
                Some(&format!("{task}-verdict-findings")),
            ));
        }
        if let Some(f) = &follow_ups {
            files.push(copy_to(
                "reports",
                seq,
                f,
                Some(&format!("{task}-verdict-follow-ups")),
            ));
        }
        let mut out = vec![pending(
            EventKind::SupervisionVerdict {
                task: task.clone(),
                verdict,
                report: files[0].dest.clone(),
                findings: findings_data.clone(),
                follow_ups: follow_ups_data.clone(),
                usage,
            },
            by.clone(),
            files,
        )];
        if verdict == backlot_model::supervise::AuditVerdict::Pass
            && let Some(target) = t.audit_for.as_ref()
            && let Some(bt) = state.tasks.get(&target.task)
            && bt.status == backlot_model::state::TaskStatus::PendingSupervision
            && bt
                .pending_supervision
                .as_ref()
                .is_some_and(|p| p.review_seq == target.review_seq)
        {
            let items = crate::follow_up_spawn::merge(
                crate::follow_up_spawn::director_items(bt, target.review_seq),
                &follow_ups_data,
            );
            let create_seq = seq + out.len() as u64;
            crate::follow_up_spawn::spawn(&mut keep, &mut out, state, bt, &items, create_seq)?;
        }
        Ok(out)
    })
    .map_err(Fail::from)
}

/// Parse and pre-check the command; the returned closure runs under
/// the append lock with the replayed state and the seq it will get.
/// `env` and `base` serve `studio new`'s `[runner_env]` PATH write.
pub fn build(caller: &Caller, cmd: Cmd, env: &Env, base: &Path) -> Result<PendingBuilder, Fail> {
    let by = caller.by();
    match cmd {
        Cmd::Help(_) => unreachable!("help is answered in cli::run"),
        Cmd::Status { .. }
        | Cmd::Records { .. }
        | Cmd::Metrics { .. }
        | Cmd::Digest { .. }
        | Cmd::Scorecard { .. }
        | Cmd::CastSuggest { .. }
        | Cmd::StageStart
        | Cmd::StageStop
        | Cmd::StageRun
        | Cmd::StageWatch { .. }
        | Cmd::StageService { .. }
        | Cmd::MachineInstall { .. }
        | Cmd::Runners { .. }
        | Cmd::Guide { .. }
        | Cmd::Skill(_)
        | Cmd::Repos { .. }
        | Cmd::StudioPrune { .. }
        | Cmd::StudioDelete { .. }
        | Cmd::StudioMigrate { .. }
        | Cmd::StudioList { .. }
        | Cmd::StudioRestore { .. }
        // `studio cast set` is answered by `verbs::cast_set`, which
        // appends its own events with the diff in hand.
        | Cmd::StudioCast(_)
        | Cmd::StudioCheck(_)
        | Cmd::CheckRun { .. }
        | Cmd::PermsRevoke { .. }
        | Cmd::Permit(_)
        | Cmd::Server(..)
        | Cmd::TellHollywood { .. } => {
            unreachable!("commands without a ledger event do not append")
        }
        Cmd::Hollywood(..)
        | Cmd::Card(..)
        | Cmd::HouseRule(..)
        | Cmd::Design(..)
        | Cmd::Decide { .. }
        | Cmd::RepoNote(..) => {
            unreachable!("Hollywood's, design's, decide's and repo-note's own handlers append outside commands::build")
        }
        cmd @ Cmd::StudioNew { .. } => {
            let (builder, guard) = build_studio_new(caller, cmd, env, base)?;
            debug_assert!(
                guard.is_none(),
                "multi-member StudioNew must run via build_studio_new to hold rollback guard"
            );
            Ok(builder)
        }
        Cmd::ReqRevise { source, summary } => {
            let file = source_file(&source)?;
            must_exist(&file, "--file")?;
            Ok(Box::new(move |state, _| {
                let version = state.requirement_version + 1;
                Ok(pending(
                    EventKind::ReqVersion {
                        version,
                        file: format!("req/v{version}.md"),
                        summary,
                    },
                    by,
                    vec![PendingFile {
                        src: file,
                        dest: format!("req/v{version}.md"),
                        append: None,
                    }],
                ))
            }))
        }
        Cmd::PlanRequest => Ok(Box::new(move |_, _| {
            Ok(pending(
                EventKind::MessageQueued {
                    to: "writer".into(),
                    file: None,
                    purpose: Some("plan".into()),
                    source_seq: None,
                    about: None,
                    for_role: None,
                    prompt: None,
                },
                by,
                Vec::new(),
            ))
        })),
        Cmd::PlanPublish { plan_kind, file } => {
            must_exist(&file, "--file")?;
            if plan_kind == PlanKind::Acceptance {
                lint_acceptance_file(&file)?;
            }
            let kind = match plan_kind {
                PlanKind::Plan => "plan",
                PlanKind::Acceptance => "acceptance",
            };
            Ok(Box::new(move |state, seq| {
                let pf = copy_to("plan", seq, &file, Some(kind));
                Ok(pending(
                    EventKind::PlanPublished {
                        plan_kind,
                        file: pf.dest.clone(),
                        requirement_version: state.requirement_version,
                    },
                    by,
                    vec![pf],
                ))
            }))
        }
        Cmd::Dispatch { file } => message_cmd(by, file, "director".into(), Some("dispatch")),
        Cmd::Ask { file } => {
            if caller.role == "producer" {
                return Err(Fail::refused(
                    "the producer asks the person with: backlot tell user --file <file> --ask",
                ));
            }
            message_cmd(by, file, "producer".into(), None)
        }
        Cmd::AskPrompt {
            role,
            advise,
            why,
        } => ask_prompt_cmd(by, &caller.role, role, advise, why),
        Cmd::AskAcknowledge { role, target } => {
            if caller.role != "user" {
                return Err(Fail::refused("acknowledging a question is the user's"));
            }
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::AskAcknowledged {
                        role: role.clone(),
                        target,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::AskRun {
            argv,
            why,
            cwd,
            command,
            ..
        } => {
            let role = caller.role.clone();
            let task = caller.task.clone();
            let cwd_s = cwd
                .unwrap_or_else(|| PathBuf::from("."))
                .to_string_lossy()
                .into_owned();
            let cmd_s =
                crate::guard_rules::cap_command(&command.unwrap_or_else(|| argv.join(" ")));
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::OutwardRequested {
                        role,
                        task,
                        command: cmd_s,
                        cwd: cwd_s,
                        argv,
                        why,
                        hosts: Vec::new(),
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::AskRemote { hosts, why } => {
            let role = caller.role.clone();
            let task = caller.task.clone();
            let cmd_s = format!("backlot ask --remote {}", hosts.join(","));
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::OutwardRequested {
                        role,
                        task,
                        command: cmd_s,
                        cwd: ".".into(),
                        argv: Vec::new(),
                        why,
                        hosts,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::Tell {
            role,
            source,
            ask,
            note,
            answer,
        } => tell_cmd(
            caller,
            &role,
            source_file(&source)?,
            ask,
            note,
            answer,
            true,
        ),
        Cmd::Report { node, file, .. } => {
            must_exist(&file, "--file")?;
            let to = report_to(&caller.role)?;
            Ok(Box::new(move |state, seq| {
                let mut pf = copy_to("reports", seq, &file, Some(&sanitize(&node)));
                pf.append = crate::checks::failing_section(state);
                Ok(pending(
                    EventKind::ReportSent {
                        to,
                        node,
                        file: pf.dest.clone(),
                    },
                    by,
                    vec![pf],
                ))
            }))
        }
        Cmd::TaskNew {
            title,
            task_kind,
            acceptance_file,
            depends_on,
            supervised,
            ..
        } => {
            if supervised {
                return Err(Fail::refused(
                    "task new --supervised must use append_task_new",
                ));
            }
            must_exist(&acceptance_file, "--acceptance-file")?;
            lint_acceptance_file(&acceptance_file)?;
            Ok(Box::new(move |state, seq| {
                let id = format!("t{}", state.tasks.len() + 1);
                let pf = copy_to(
                    "plan",
                    seq,
                    &acceptance_file,
                    Some(&format!("{id}-acceptance")),
                );
                Ok(pending(
                    EventKind::TaskCreated {
                        task: id,
                        title,
                        task_kind,
                        requirement_version: state.requirement_version,
                        acceptance: pf.dest.clone(),
                        dependencies: depends_on,
                        follow_up_for: None,
                    },
                    by,
                    vec![pf],
                ))
            }))
        }
        Cmd::TaskSupervise => {
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |_, _| {
                Ok(pending(EventKind::TaskSupervised { task }, by, Vec::new()))
            }))
        }
        Cmd::Cast {
            actor,
            reason,
            priority,
            readonly,
        } => {
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |state, _| {
                let cand = state
                    .studio
                    .as_ref()
                    .and_then(|s| s.candidates.iter().find(|c| c.name == actor))
                    .ok_or_else(|| Fail::refused(format!("'{actor}' is not a studio candidate")))?;
                let mut identity = cand.actor();
                if readonly {
                    identity.permission_profile = "readonly".into();
                }
                Ok(pending(
                    EventKind::TaskCast {
                        task,
                        candidate: cand.name.clone(),
                        actor: identity,
                        reason,
                        tier_override: false,
                        priority,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::Priority { level } => {
            person_gate(caller)?;
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::TaskPriority {
                        task,
                        priority: level,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::Reopen { person } => {
            person_gate(caller)?;
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::RoleReopen { role: person },
                    by,
                    Vec::new(),
                ))
            }))
        }
        // `close` releases the hold: a live held person stops being
        // desired and the stage's Stop path records `role.closed`.
        Cmd::Close { person } => {
            person_gate(caller)?;
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::RoleRelease { role: person },
                    by,
                    Vec::new(),
                ))
            }))
        }
        // `restart` is a person's: the stage stops the terminal and
        // launches the role again (L2). A finished studio refuses.
        Cmd::Restart {
            person,
            fresh,
            reason,
        } => {
            person_gate(caller)?;
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::RoleRestart {
                        role: person,
                        fresh,
                        reason: (!reason.is_empty()).then_some(reason),
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        // `recast` is the user's — a role terminal is refused before
        // the ledger is read, exactly like `card apply`.
        Cmd::Recast {
            person,
            runner,
            model,
            effort,
            permission_profile,
            reason,
        } => {
            // The new runner must launch here: the same supported and
            // installed check `studio new --dry-run` runs, including
            // the `[runner_env]` PATH write a runner past the
            // inherited PATH needs (skipped for machine studios whose
            // runners live on the remote machine).
            let named = std::collections::BTreeSet::from([runner.clone()]);
            let machine = store::load_state(&store::studio_dir(base, &caller.studio))
                .ok()
                .and_then(|s| s.studio)
                .is_some_and(|s| s.machine.is_some());
            crate::draft::check_runners_for(base, &named, env, machine)?;
            Ok(Box::new(move |state, _| {
                let current = backlot_model::recast::current_identity(state, &person)
                    .map_err(|e| Fail::refused(e.to_string()))?
                    .ok_or_else(|| {
                        Fail::refused(format!(
                            "'{person}' is not a fixed role or an actor of this studio"
                        ))
                    })?;
                let actor = ActorIdentity {
                    runner,
                    runner_version: None,
                    model,
                    effort,
                    permission_profile: permission_profile
                        .unwrap_or_else(|| current.permission_profile.clone()),
                };
                backlot_model::recast::check(state, &person, &actor)
                    .map_err(|e| Fail::refused(e.to_string()))?;
                Ok(pending(
                    EventKind::RoleRecast {
                        role: person,
                        actor,
                        reason: (!reason.is_empty()).then_some(reason),
                        card: None,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        // `approve` answers an open `permission prompt` attention on
        // the person — the model refuses when none is open (D9: no
        // prompt answered without a recorded decision). The person
        // answers; no role does.
        Cmd::Approve { person, decision, .. } => {
            approval_gate(caller)?;
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::RoleApproval {
                        role: person,
                        decision,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        // `attention clear` resolves a still-open attention by hand:
        // stage-restart leftovers and prompts the passes could not
        // prove gone (S12d). Clearing one that is not open — or a
        // seq that was never an attention — is refused.
        Cmd::AttentionClear { target } => {
            person_gate(caller)?;
            let who = caller.role.clone();
            Ok(Box::new(move |state, _| {
                if !state.open_attention().any(|a| a.seq == target) {
                    return Err(Fail::refused(format!("no open attention {target}")));
                }
                Ok(pending(
                    EventKind::AttentionCleared {
                        target,
                        reason: Some(format!("cleared by {who}")),
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        // `studio finish` ends the studio and is the person's alone:
        // a role reports the studio ready and the person finishes it
        // from the lot. The model refuses while any task is not
        // terminal, naming them. A studio with no requirement and no
        // tasks refuses unless `--force` — an accidental finish of a
        // just-made studio (L5).
        Cmd::StudioMemberAdd { .. } => {
            Err(Fail::refused("internal: studio member add is handled before commands::build"))
        }
        Cmd::StudioFinish { reason, force } => studio_finish_build(by, reason, force),
        Cmd::StudioReopen { reason } => {
            // Reopening is the person's: a role terminal cannot do it,
            // and Hollywood's own ledger has no say — it may only ask
            // with a `reopen-studio` card the person applies.
            if caller.role != "user" {
                return Err(Fail::refused(
                    "reopening the studio is the person's call — hollywood may propose a reopen-studio card",
                ));
            }
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::StudioReopened {
                        reason,
                        card: None,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::StudioKind { kind, reason } => Ok(Box::new(move |_, _| {
            Ok(pending(
                EventKind::StudioKindSet {
                    studio_kind: kind,
                    reason,
                },
                by,
                Vec::new(),
            ))
        })),
        Cmd::StudioCoach { muted, reason } => {
            if caller.role != "user" {
                return Err(Fail::refused("muting coaching is the user's call"));
            }
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::StudioCoach { muted, reason },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::StudioHold { reason } => Ok(Box::new(move |_, _| {
            Ok(pending(EventKind::StudioHeld { reason }, by, Vec::new()))
        })),
        Cmd::StudioUnhold => Ok(Box::new(move |_, _| {
            Ok(pending(EventKind::StudioUnheld {}, by, Vec::new()))
        })),
        Cmd::StudioPark { reason } => {
            if !matches!(caller.role.as_str(), "user" | "hollywood") {
                return Err(Fail::refused(
                    "the user or hollywood can park a studio; studio roles cannot",
                ));
            }
            Ok(Box::new(move |state, _| {
            if let Some(blocker) = backlot_model::park::ledger_blockers(state).first() {
                return Err(Fail::refused(format!(
                    "cannot park while {}",
                    blocker.detail
                )));
            }
            Ok(pending(
                EventKind::StudioParked {
                    quiet_since_ms: None,
                    reason,
                },
                by,
                Vec::new(),
            ))
            }))
        }
        Cmd::StudioUnpark { reason } => {
            if !matches!(caller.role.as_str(), "user" | "hollywood") {
                return Err(Fail::refused(
                    "the user or hollywood can unpark a studio; studio roles cannot",
                ));
            }
            Ok(Box::new(move |_, _| {
            Ok(pending(
                EventKind::StudioUnparked {
                    cause: "manual".into(),
                    reason,
                },
                by,
                Vec::new(),
            ))
            }))
        }
        Cmd::Halt { reason } => Ok(Box::new(move |_, _| {
            Ok(pending(
                EventKind::StudioHalted { reason },
                by,
                Vec::new(),
            ))
        })),
        Cmd::Resume {
            note,
            false_positive,
        } => Ok(Box::new(move |_, _| {
            Ok(pending(
                EventKind::StudioResumed {
                    note,
                    false_positive,
                },
                by,
                Vec::new(),
            ))
        })),
        Cmd::Deliver {
            commits,
            report,
            checks,
            usage,
            ..
        } => {
            must_exist(&report, "--report")?;
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |state, seq| {
                let t = state
                    .tasks
                    .get(&task)
                    .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
                let cast = t
                    .cast
                    .clone()
                    .ok_or_else(|| Fail::refused(format!("task '{task}' has no cast")))?;
                let mut pf = copy_to(
                    "reports",
                    seq,
                    &report,
                    Some(&format!("{task}-d{}", t.deliveries.len() + 1)),
                );
                pf.append = crate::checks::failing_section(state);
                Ok(pending(
                    EventKind::TaskDelivered {
                        task: task.clone(),
                        delivery: t.deliveries.len() as u32 + 1,
                        actor: cast.actor,
                        commits: commits.unwrap_or_default(),
                        report: pf.dest.clone(),
                        requirement_version: t.requirement_version,
                        checks,
                        usage,
                    },
                    by,
                    vec![pf],
                ))
            }))
        }
        Cmd::Block { reason } => {
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::TaskState {
                        task,
                        state: TaskStateChange::Blocked,
                        reason,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::TaskState { change, reason } => {
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::TaskState {
                        task,
                        state: change,
                        reason,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::Review { .. } | Cmd::Verdict { .. } => Err(Fail::refused(
            "review and verdict append through commands::append_review and commands::append_verdict",
        )),
        Cmd::Finding { delivery, findings } => {
            let findings_data: Vec<Finding> = read_findings(&findings, "--findings")?;
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |_, seq| {
                let pf = copy_to("reports", seq, &findings, Some("finding"));
                Ok(pending(
                    EventKind::TaskFinding {
                        task,
                        delivery,
                        findings: findings_data,
                    },
                    by,
                    vec![pf],
                ))
            }))
        }
        Cmd::Dispute { reason } => {
            let task = caller.task.clone().unwrap_or_default();
            Ok(Box::new(move |state, _| {
                let t = state
                    .tasks
                    .get(&task)
                    .ok_or_else(|| Fail::refused(format!("no task '{task}'")))?;
                let outcome = t.latest_supervision.as_ref().ok_or_else(|| {
                    Fail::refused(format!("task '{task}' has no supervision verdict to dispute"))
                })?;
                if outcome.verdict != backlot_model::supervise::AuditVerdict::ChangesRequested {
                    return Err(Fail::refused(format!(
                        "task '{task}' latest supervision verdict is '{}', nothing to dispute",
                        outcome.verdict
                    )));
                }
                Ok(pending(
                    EventKind::TaskDisputed {
                        task,
                        audit_task: outcome.audit_task.clone(),
                        delivery: outcome.delivery,
                        reason,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
        Cmd::Correct { event, reason, set } => Ok(Box::new(move |_, _| {
            Ok(pending(
                EventKind::Correction {
                    target: event,
                    reason,
                    set,
                },
                by,
                Vec::new(),
            ))
        })),
        // `report show` / `msg show` are read-only — `hwood_read` serves them
        // and the append path never sees them (R24).
        Cmd::ReportShow { .. } => Err(Fail::refused("report show appends nothing")),
        Cmd::MsgShow { .. } => Err(Fail::refused("msg show appends nothing")),
        Cmd::Artifact(_) => Err(Fail::refused("artifact command runs via cli_run")),
        Cmd::Evidence(_) => Err(Fail::refused("evidence command runs via cli_run")),
        Cmd::Progress { source, kind } => {
            let text = read_progress_source(&source)?;
            let role = caller.role.clone();
            let task = if backlot_model::state::actor_task(&role).is_some() || role == "actor" {
                caller.task.clone()
            } else {
                None
            };
            Ok(Box::new(move |_, _| {
                Ok(pending(
                    EventKind::RoleProgress {
                        role,
                        task,
                        text,
                        progress_kind: kind,
                    },
                    by,
                    Vec::new(),
                ))
            }))
        }
    }
}

/// Read and normalize progress text from `--file`, `--text`, `--stdin`, or positional line.
pub(crate) fn read_progress_source(source: &crate::args::TextSource) -> Result<String, Fail> {
    let raw = match source {
        crate::args::TextSource::File(path) => {
            must_exist(path, "--file")?;
            fs::read_to_string(path)
                .map_err(|e| Fail::refused(format!("--file {}: {e}", path.display())))?
        }
        crate::args::TextSource::Text(t) => t.clone(),
        crate::args::TextSource::Stdin => unreachable!("stdin is materialized before build"),
    };
    let text = backlot_model::event::normalize_progress_text(&raw);
    if text.is_empty() {
        return Err(Fail::refused("progress text must be nonempty"));
    }
    Ok(text)
}

/// Validate `backlot ask --run` against the studio's `PushPolicy` and role work area.
pub(crate) fn validate_ask_run(
    sdir: &Path,
    state: &StudioState,
    caller: &Caller,
    env: &Env,
    cwd: Option<&Path>,
    argv: &[String],
) -> Result<(String, PathBuf), Fail> {
    crate::hcard_outward::validate_ask_run(sdir, state, caller, env, cwd, argv)
}

/// Validate `backlot ask --remote` against the role's key and current remote grants.
pub(crate) fn validate_ask_remote(
    state: &StudioState,
    caller: &Caller,
    hosts: &[String],
) -> Result<(), Fail> {
    if caller.role == "user" {
        return Err(Fail::refused("ask --remote is for a studio role"));
    }
    let Some(role_key) = backlot_model::permit::resolve_role_key(state, &caller.role) else {
        return Err(Fail::refused(format!(
            "cannot resolve role key for '{}'",
            caller.role
        )));
    };
    if role_key == "hollywood" {
        return Err(Fail::refused("hollywood cannot request remote host access"));
    }
    if hosts.is_empty() {
        return Err(Fail::refused("ask --remote needs at least one host"));
    }
    let granted = backlot_model::permit::remote_hosts_for(state, &role_key);
    if hosts.iter().all(|h| granted.contains(h)) {
        return Err(Fail::refused(format!(
            "{role_key} already has remote access to {}",
            hosts.join(", ")
        )));
    }
    Ok(())
}

/// Build the `studio.finished` append closure — shared between `backlot studio finish`,
/// the remote doc queue handler, and the `finish-studio` card.
pub(crate) fn studio_finish_build(
    by: backlot_model::EventBy,
    reason: String,
    force: bool,
) -> Result<PendingBuilder, Fail> {
    if by.role != "user" {
        return Err(Fail::refused(FINISH_IS_THE_PERSONS_CALL));
    }
    Ok(Box::new(move |state, _| {
        if !force
            && state.requirement_version == 0
            && state.tasks.is_empty()
            && state.plans.is_empty()
        {
            return Err(Fail::refused(
                backlot_model::validate::Refusal::NothingBuilt.to_string(),
            ));
        }
        Ok(pending(
            EventKind::StudioFinished { reason },
            by,
            Vec::new(),
        ))
    }))
}

/// Append `studio.finished` and write the studio's scorecard — the shared
/// implementation behind `backlot studio finish` and `CardAction::FinishStudio`.
pub(crate) fn finish_studio(
    base: &Path,
    studio: &str,
    by: backlot_model::EventBy,
    reason: String,
    force: bool,
) -> Result<(backlot_model::Event, Option<String>), Fail> {
    let built = studio_finish_build(by, reason, force)?;
    let event = store::append(&store::studio_dir(base, studio), built)?;
    let scorecard_note = crate::scorecard_cli::write_at_finish(base, studio);
    Ok((event, scorecard_note))
}
