//! Hand-written argument parsing for the studio commands, in the style
//! of `crates/hc-tui/src/cli.rs`. Common caller flags `--studio`,
//! `--as`, `--task` work on every command. The per-command parsers
//! live in `args_studio` and `args_task`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use backlot_model::event::{
    ApprovalDecision, Check, PlanKind, Priority, ProgressKind, StudioKind, StudioMode,
    TaskStateChange, Verdict,
};

use crate::cli::Fail;
use crate::{args_decide, args_design, args_hwood, args_skill, args_studio, args_task};

#[derive(Default, Clone)]
pub struct Common {
    pub studio: Option<String>,
    pub role: Option<String>,
    pub task: Option<String>,
    /// `--session`/`--remote`, as the TUI takes them. Used only when a
    /// command must reach the core (no `BACKLOT_STATE_DIR`, or the
    /// stage commands).
    pub session: Option<String>,
    pub remote: Option<String>,
    pub server: Option<String>,
    /// `--via <agent>`: the coding agent acting for the person, recorded
    /// on events written `--as user` as `agent:<name>`.
    pub via: Option<String>,
}

pub use crate::args_source::TextSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestFormat {
    Md,
    Json,
}

pub(crate) use crate::args_source::Source;
pub(crate) use crate::args_usage::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalScope {
    Once,
    Role,
    Studio,
}

impl ApprovalScope {
    pub fn parse(v: &str) -> Option<Self> {
        match v {
            "once" => Some(Self::Once),
            "role" => Some(Self::Role),
            "studio" => Some(Self::Studio),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactCmd {
    Freeze {
        file: PathBuf,
        kind: backlot_model::event::ArtifactKind,
        name: Option<String>,
        note: Option<String>,
        json: bool,
    },
    List {
        json: bool,
    },
    Path {
        id: String,
    },
    Verify {
        id: Option<String>,
        json: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceCmd {
    Check {
        json: bool,
    },
    Record {
        run_id: String,
        outcome: backlot_model::event::EvidenceOutcome,
        permit_id: Option<String>,
        attempt: Option<u32>,
        artifact_id: Option<String>,
        file: Option<PathBuf>,
        exit_code: Option<i32>,
        note: Option<String>,
        json: bool,
    },
    Status {
        json: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermitCmd {
    Grant {
        person: String,
        path: Option<String>,
        shell: Option<String>,
        reason: String,
        max_uses: Option<u32>,
        retry_after_fix: bool,
        evidence_run: bool,
    },
    List {
        role: Option<String>,
        json: bool,
    },
    Log {
        role: String,
        json: bool,
    },
    Revoke {
        id: String,
    },
}

pub enum Cmd {
    Help(&'static str),
    StudioNew {
        /// `Some` always without `--interactive`; the wizard asks for
        /// what the flags left unset.
        title: Option<String>,
        repo: Option<String>,
        cast_file: Option<PathBuf>,
        /// `--dry-run`: every `studio new` check plus the draft's own
        /// (name free, repo is git, runners installed, caps seat the
        /// fixed roles) — nothing recorded, nothing created.
        dry_run: bool,
        /// `--interactive`: the wizard asks on the terminal for what
        /// is missing (U2).
        interactive: bool,
        /// `--mode standard|experimental` — overrides the cast
        /// file's `mode`; `None` leaves the TOML or the default.
        mode: Option<StudioMode>,
        /// `--kind fix|feature|investigate|review` — the development
        /// kind recorded on `studio.created`. `None` leaves it for the
        /// producer to propose.
        kind: Option<StudioKind>,
        /// `--init`: a plain directory becomes a repository with an
        /// empty initial commit (D4).
        init: bool,
        /// `--no-git`: a plain directory binds with no git at all —
        /// reduced isolation, every role shares it (D4).
        no_git: bool,
        /// `--member [<name>=]<path>[#<ref>]`: existing member repositories
        /// linked as detached worktrees into `<studio>/workspace/`.
        members: Vec<backlot_model::members::MemberSpec>,
        /// `--new-repo <name>[#<branch>]`: new empty repositories
        /// initialized into `<studio>/workspace/`.
        new_repos: Vec<backlot_model::members::NewRepoSpec>,
        /// `--ask <text>` / `--ask-file <f>`: the person's first
        /// message to the new producer, queued as a `tell` after
        /// `studio.created`. `None` starts the studio with no
        /// requirement, as before.
        ask: Option<TextSource>,
        /// `--machine <name>` (B4): the machine the studio's role
        /// terminals run on. `None` is the hub.
        machine: Option<String>,
        /// `--install` (B4 slice 8): install/upgrade the machine's
        /// shared `backlot` binary before creating the studio.
        install: bool,
    },
    /// `backlot machine install <machine>` (B4 slice 8): install the hub's
    /// matching `backlot` binary on the machine (person-only).
    MachineInstall {
        machine: String,
    },
    ReqRevise {
        source: TextSource,
        summary: String,
    },
    PlanRequest,
    PlanPublish {
        plan_kind: PlanKind,
        file: PathBuf,
    },
    Dispatch {
        file: PathBuf,
    },
    Report {
        node: String,
        file: PathBuf,
    },
    /// `report show --studio <s> --file <relpath>` (G3): streams a
    /// studio artifact under `reports/`, `checks/`, `attention/` or
    /// `requirements/` to stdout — read-only, no event appended.
    ReportShow {
        file: PathBuf,
    },
    /// `msg show <seq> [--json]`: reads one message/design/report/finding
    /// entry from the caller's own studio ledger — read-only.
    MsgShow {
        seq: u64,
        json: bool,
    },
    Ask {
        file: PathBuf,
    },
    AskPrompt {
        role: String,
        advise: ApprovalDecision,
        why: String,
    },
    AskAcknowledge {
        role: String,
        target: u64,
    },
    AskRun {
        argv: Vec<String>,
        why: Option<String>,
        cwd: Option<PathBuf>,
        command: Option<String>,
        evidence: bool,
    },
    AskRemote {
        hosts: Vec<String>,
        why: Option<String>,
    },
    PermsRevoke {
        id: String,
    },
    Tell {
        role: String,
        source: TextSource,
        /// `--ask`: a `tell user` that is a question awaiting the person.
        ask: bool,
        /// `--note`: explicitly send a `tell user` with `?` as plain information.
        note: bool,
        /// `--answer <seq>`: the supervisor's answer to a consult.
        answer: Option<u64>,
    },
    /// `decide --id AD-<n> --file <path> [--supersedes AD-<m>] [--notify <roles>|active-actors]`
    Decide {
        id: String,
        file: PathBuf,
        supersedes: Option<String>,
        notify: Option<String>,
    },
    /// `repo-note propose|show|remove`: machine-local, repo-scoped operator notes.
    RepoNote(RepoNoteCmd),
    /// `house-rule list|show|disable|enable|remove`: operator-approved house rules.
    HouseRule(HouseRuleCmd),
    /// `progress "<line>"` / `progress --file <f>`: role's optional step update.
    Progress {
        source: TextSource,
        kind: ProgressKind,
    },
    /// `tell hollywood ("<text>" | --text <msg> | --stdin)`: the user's line to the overseer.
    TellHollywood {
        source: TextSource,
        /// `--about <studio>`: the line is about this studio (never
        /// the caller's BACKLOT_STUDIO scope).
        about: Option<String>,
    },
    TaskNew {
        title: String,
        task_kind: String,
        acceptance_file: PathBuf,
        depends_on: Vec<String>,
        supervised: bool,
        protect_paths: Vec<String>,
        evidence_policy: backlot_model::event::EvidencePolicy,
        preflight_check: Option<String>,
        required_artifacts: Vec<String>,
    },
    TaskSupervise,
    TaskState {
        change: TaskStateChange,
        reason: String,
    },
    Verdict {
        verdict: backlot_model::supervise::AuditVerdict,
        report: PathBuf,
        findings: Option<PathBuf>,
        follow_ups: Option<PathBuf>,
        usage: Option<backlot_model::event::Usage>,
    },
    Dispute {
        reason: String,
    },
    Cast {
        actor: String,
        reason: String,
        priority: Option<Priority>,
        readonly: bool,
    },
    /// `cast --task <id> --suggest [--json]` (L3): the candidates'
    /// factual records for that task's kind — read-only, appends
    /// nothing (D8).
    CastSuggest {
        json: bool,
    },
    Priority {
        level: Priority,
    },
    Reopen {
        person: String,
    },
    Close {
        person: String,
    },
    /// `restart --person <role> [--fresh] [--reason <r>]`: stop the
    /// person's terminal and launch it again under the same identity,
    /// resuming the recorded session unless `--fresh`.
    Restart {
        person: String,
        fresh: bool,
        reason: String,
    },
    /// `recast --person <role> --runner <r> --model <m> [--effort <e>]
    /// [--permission-profile standard|worktree] [--reason <r>]` — the
    /// user's; the permission profile is kept from the current
    /// identity when the flag is absent.
    Recast {
        person: String,
        runner: String,
        model: String,
        effort: Option<String>,
        permission_profile: Option<String>,
        reason: String,
    },
    Approve {
        person: String,
        decision: ApprovalDecision,
        scope: ApprovalScope,
        max_uses: Option<u32>,
        retry_after_fix: bool,
        evidence_run: bool,
    },
    /// `permit list|revoke`: inspect or withdraw remembered grants.
    Permit(PermitCmd),
    /// `artifact freeze|list|path|verify`: immutable read-only studio artifacts.
    Artifact(ArtifactCmd),
    AttentionClear {
        target: u64,
    },
    /// `studio member add`: add one repository to a running workspace studio,
    /// or convert a finished single-repository studio while adding it.
    StudioMemberAdd {
        member: Option<backlot_model::members::MemberSpec>,
        new_repo: Option<backlot_model::members::NewRepoSpec>,
        repo_name: Option<String>,
        reason: String,
        dry_run: bool,
        json: bool,
    },
    /// `studio cast`: the studio's cast after creation. `show [--json]`
    /// prints the effective cast as a cast file; `set --file <toml>
    /// [--dry-run] [--json]` records it.
    StudioCast(CastCmd),
    /// `studio check add|remove`: user-only addition or removal of a
    /// single stage check on `studio.cast`.
    StudioCheck(crate::args_studio_check::CheckCmd),
    /// `check-run [<name>] [--verbose]`: run the studio's declared
    /// `[[checks]]` inside the caller's work area without appending to
    /// `events.jsonl`.
    CheckRun {
        name: Option<String>,
        subset: Vec<String>,
        verbose: bool,
    },
    StudioCoach {
        muted: bool,
        reason: Option<String>,
    },
    StudioFinish {
        reason: String,
        /// `--force`: finish a studio with no requirement and no
        /// tasks anyway (L5).
        force: bool,
    },
    /// `studio reopen --reason <r>`: the person brings a finished
    /// studio back. The name comes from `--studio`/`BACKLOT_STUDIO`
    /// like every studio command.
    StudioReopen {
        reason: String,
    },
    /// `studio hold [--reason <r>]`: user or Hollywood holds a READY
    /// studio out of needs-you until new work arrives or `unhold`.
    StudioHold {
        reason: Option<String>,
    },
    /// `studio unhold`: user or Hollywood clears `studio.held`.
    StudioUnhold,
    /// `studio park [--reason <r>]`: user or Hollywood closes the fixed seats now.
    StudioPark {
        reason: Option<String>,
    },
    /// `studio unpark [--reason <r>]`: user or Hollywood wants both fixed seats again.
    StudioUnpark {
        reason: Option<String>,
    },
    /// `studio kind --kind <k> --reason <r>`: record the studio's kind
    /// after creation — the person's, or the producer writing down what
    /// the person agreed.
    StudioKind {
        kind: StudioKind,
        reason: String,
    },
    /// `halt --reason <text>`: freeze new `task.cast` dispatches without killing or pausing running tasks.
    Halt {
        reason: String,
    },
    /// `resume [--note <text>] [--false-positive]`: clear an explicit halt (`director`, `producer`, or `user`).
    Resume {
        note: Option<String>,
        false_positive: bool,
    },
    /// `studio prune`: remove a finished studio's worktrees and
    /// `backlot/<studio>/*` branches — never its ledger.
    StudioPrune {
        studio: Option<String>,
        all_finished: bool,
        dry_run: bool,
        force: bool,
        json: bool,
    },
    /// `studio delete`: finish (if live), close terminals, prune
    /// worktrees/branches safely, and archive the ledger.
    StudioDelete {
        studio: Option<String>,
        dry_run: bool,
        force: bool,
        json: bool,
    },
    /// `studio migrate [<studio> | --all] [--dry-run]`: rewrite the
    /// ledger at the current schema version — no event is appended.
    StudioMigrate {
        studio: Option<String>,
        all: bool,
        dry_run: bool,
    },
    Deliver {
        commits: Option<String>,
        report: PathBuf,
        checks: Vec<Check>,
        /// Runner-reported token/cost figures (P4a) — `None` when
        /// no `--tokens-*`/`--cost-usd` flag came in.
        usage: Option<backlot_model::event::Usage>,
        /// Evidence files/directories to verify in git (`vcs`) or freeze into
        /// `<studio>/artifacts/` (`artifact`).
        evidence: Vec<PathBuf>,
    },
    Block {
        reason: String,
    },
    Review {
        delivery: u32,
        verdict: Verdict,
        conclusion: String,
        findings: Option<PathBuf>,
        upstream_changes: Option<PathBuf>,
        follow_ups: Option<PathBuf>,
    },
    Finding {
        delivery: u32,
        findings: PathBuf,
    },
    Correct {
        event: u64,
        reason: String,
        set: BTreeMap<String, String>,
    },
    Status {
        json: bool,
        /// `--all`: every studio, then Hollywood's cards.
        all: bool,
        /// `--full`: the complete ledger state in `--json` (S1-d). The
        /// default JSON leaves out pure bookkeeping history; every field
        /// stays reachable with this flag.
        full: bool,
    },
    Records {
        json: bool,
        /// `--all`: every studio's log (the default without a pin).
        all: bool,
        /// `--kind <task_kind>`: only records of that task kind.
        kind: Option<String>,
    },
    Metrics {
        json: bool,
        all: bool,
        since: Option<String>,
    },
    Digest {
        all: bool,
        since: Option<String>,
        format: DigestFormat,
    },
    /// `scorecard [--studio <id>] [--json]` — one studio's capability
    /// measures, read-only from its ledger.
    Scorecard {
        json: bool,
    },
    StageStart,
    StageStop,
    StageRun,
    StageWatch {
        target: Option<String>,
        /// `--restart`: keep the stage alive, including reconnecting
        /// the core after an `hc` restart.
        restart: bool,
    },
    /// `backlot stage service [--print | --write] [--session <s>]` —
    /// the systemd `--user` supervisor for `stage watch --restart`.
    StageService {
        /// `--write` instead of the default `--print`.
        write: bool,
    },
    /// `backlot guide [<topic>] [--grep <word>] [--full]` — backlot's
    /// own docs, compiled into the binary, read-only (never a disk
    /// search). `--full` prints a large topic's whole file instead of
    /// its default outline.
    Guide {
        topic: Option<String>,
        grep: Option<String>,
        full: bool,
    },
    /// `backlot skill install|status|show|uninstall` — the Agent Skills
    /// file shipped in the binary, for every coding agent on the machine.
    Skill(SkillCmd),
    /// `backlot runners [--json]` — the detector's table (U5) or the
    /// G4 document, read-only.
    Runners {
        json: bool,
    },
    /// `backlot repos [--json] [--from <dir>] [--all]` — the G4
    /// directory listing the New Studio dialog browses.
    Repos {
        json: bool,
        from: Option<String>,
        /// `--all`: include `.`-prefixed directories.
        all: bool,
    },
    /// `backlot studio list [--json] [--archived]` — every studio
    /// under every core's state directory (or the archived ones),
    /// read-only.
    StudioList {
        json: bool,
        /// `--archived`: list the ledgers under `archive/`.
        archived: bool,
    },
    /// `backlot studio restore <archived-name> [--as <new-name>]
    /// [--dry-run]` — bring an archived studio back, finished.
    StudioRestore {
        archived: String,
        new_name: Option<String>,
        dry_run: bool,
        json: bool,
    },
    /// `backlot hollywood propose|report` — Hollywood's own ledger.
    Hollywood(HollywoodCmd),
    /// `backlot card list|apply|cancel` — the card gate (D17a).
    Card(CardCmd),
    /// `backlot design open|write|supplement|note|next|sign|show` — opening design discussion.
    Design(DesignCmd),
    /// `backlot evidence check|record|status` — HEAD-pinned preflight and evidence budget accounting.
    Evidence(EvidenceCmd),
    /// `backlot server run|start|stop|adopt|service` — single-server mode (B3).
    Server(ServerCmd),
}

/// Subcommands under `backlot skill`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillCmd {
    /// `install [--agent <name>[,…]] [--dry-run] [--force]`: write
    /// `<dir>/backlot/SKILL.md` for every detected agent, or only the
    /// named ones.
    Install {
        agents: Vec<String>,
        dry_run: bool,
        force: bool,
    },
    /// `status`: where the skill is installed and whether each copy is
    /// current, stale or foreign.
    Status { json: bool },
    /// `show`: print the skill the binary carries.
    Show,
    /// `uninstall`: remove only the copies backlot wrote.
    Uninstall,
}

/// Subcommands under `backlot studio cast`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CastCmd {
    /// `show [--json]`: the effective cast as a cast file, or the same
    /// settings structured.
    Show { json: bool },
    /// `set --file <toml> [--dry-run] [--json]`: validate (and, unless
    /// `--dry-run`, record) the file as the studio's cast.
    Set {
        file: PathBuf,
        dry_run: bool,
        json: bool,
    },
}

/// Subcommands under `backlot server`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerCmd {
    Run,
    Start,
    Stop,
    Adopt {
        dry_run: bool,
        stop_stages: bool,
        core: Option<String>,
    },
    Service {
        write: bool,
    },
}

pub use crate::args_design::{DesignCmd, QuestionInput};
pub use crate::args_hwood::{CardCmd, HollywoodCmd};

/// Subcommands under `backlot repo-note`.
#[derive(Debug)]
pub enum RepoNoteCmd {
    Propose {
        id: String,
        text: String,
        why: String,
        member: Option<String>,
        repo: Option<String>,
    },
    Show {
        member: Option<String>,
        repo: Option<String>,
    },
    Remove {
        id: String,
        member: Option<String>,
        repo: Option<String>,
    },
}

/// Subcommands under `backlot house-rule`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HouseRuleCmd {
    List { json: bool },
    Show { id: String, json: bool },
    Disable { id: String },
    Enable { id: String },
    Remove { id: String },
}

/// Tail line of every command's usage text.
pub const COMMON: &str = "  common: --studio <name> --as <role> --task <id> --session <s> --remote <t> --server <host>[/<session>] --via <agent>";

pub(crate) fn usage(msg: impl Into<String>, u: &'static str) -> Fail {
    Fail::usage(format!("{}\n{}\n{}", msg.into(), u, COMMON))
}

pub(crate) struct It<'a> {
    it: std::iter::Peekable<std::slice::Iter<'a, String>>,
}

impl<'a> It<'a> {
    pub(crate) fn next(&mut self) -> Option<String> {
        self.it.next().cloned()
    }
    /// Value for a flag in `--x value` position.
    pub(crate) fn value(&mut self, flag: &str, u: &'static str) -> Result<String, Fail> {
        self.next()
            .ok_or_else(|| usage(format!("{flag} needs a value"), u))
    }
    /// The next word without consuming it — subcommand dispatch.
    pub(crate) fn peek(&mut self) -> Option<&str> {
        self.it.peek().map(|s| s.as_str())
    }
}

/// `--name=value` split.
pub(crate) fn eq<'a>(arg: &'a str, name: &str) -> Option<&'a str> {
    arg.strip_prefix(name)?.strip_prefix('=')
}

/// Consume a common caller flag; `true` when one was eaten.
pub(crate) fn common_flag(
    it: &mut It,
    common: &mut Common,
    arg: &str,
    u: &'static str,
) -> Result<bool, Fail> {
    macro_rules! flag {
        ($field:ident, $flag:literal) => {
            if arg == $flag {
                common.$field = Some(it.value($flag, u)?);
                return Ok(true);
            }
            if let Some(v) = eq(arg, $flag) {
                common.$field = Some(v.to_string());
                return Ok(true);
            }
        };
    }
    flag!(studio, "--studio");
    flag!(role, "--as");
    flag!(task, "--task");
    flag!(session, "--session");
    flag!(remote, "--remote");
    flag!(server, "--server");
    flag!(via, "--via");
    Ok(false)
}

pub(crate) fn parse_check(v: &str, u: &'static str) -> Result<Check, Fail> {
    let (name, result) = v
        .split_once('=')
        .ok_or_else(|| usage(format!("bad --check '{v}', want name=pass|fail"), u))?;
    match result {
        "pass" => Ok(Check {
            name: name.to_string(),
            passed: true,
        }),
        "fail" => Ok(Check {
            name: name.to_string(),
            passed: false,
        }),
        _ => Err(usage(format!("bad --check '{v}', want name=pass|fail"), u)),
    }
}

pub(crate) fn parse_set(v: &str, u: &'static str) -> Result<(String, String), Fail> {
    let (k, val) = v
        .split_once('=')
        .ok_or_else(|| usage(format!("bad --set '{v}', want key=value"), u))?;
    if k.is_empty() {
        return Err(usage(format!("bad --set '{v}', empty key"), u));
    }
    Ok((k.to_string(), val.to_string()))
}

/// A caller flag `common_flag` recognizes — the leading loop skips
/// only these, so an unknown flag still reaches the command parser's
/// own error.
fn is_common_flag(arg: &str) -> bool {
    [
        "--studio",
        "--as",
        "--task",
        "--session",
        "--remote",
        "--server",
        "--via",
    ]
    .iter()
    .any(|flag| arg == *flag || eq(arg, flag).is_some())
}

/// Per-command arg loops: `--x v` and `--x=v`, common flags anywhere,
/// `-h`/`--help` prints the command's usage.
pub fn parse(args: &[String]) -> Result<(Common, Cmd), Fail> {
    let mut common = Common::default();
    let mut it = It {
        it: args.iter().peekable(),
    };
    // Common flags may lead the command: `backlot --remote host-b
    // studio list` reads the same as `backlot studio list --remote
    // host-b`. A line with no command word behind them never reaches
    // here — `maybe_run` leaves it to the TUI's own parser.
    while let Some(arg) = it.peek().map(str::to_owned) {
        if !is_common_flag(&arg) {
            break;
        }
        it.next();
        common_flag(&mut it, &mut common, &arg, U_STATUS)?;
    }
    let Some(word) = it.next() else {
        return Err(usage("missing studio command", U_STATUS));
    };
    match word.as_str() {
        "studio" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing studio subcommand", U_STUDIO));
            };
            match sub.as_str() {
                "new" => args_studio::studio_new(&mut common, &mut it),
                "kind" => args_studio::studio_kind(&mut common, &mut it),
                "cast" => args_studio::studio_cast(&mut common, &mut it),
                "member" => args_studio::studio_member(&mut common, &mut it),
                "check" => crate::args_studio_check::studio_check(&mut common, &mut it),
                "coach" => args_studio::studio_coach(&mut common, &mut it),
                "finish" => args_studio::studio_finish(&mut common, &mut it),
                "reopen" => args_studio::studio_reopen(&mut common, &mut it),
                "hold" => args_studio::studio_hold(&mut common, &mut it),
                "unhold" => args_studio::studio_unhold(&mut common, &mut it),
                "park" => args_studio::studio_park(&mut common, &mut it),
                "unpark" => args_studio::studio_unpark(&mut common, &mut it),
                "prune" => args_studio::studio_prune(&mut common, &mut it),
                "delete" => args_studio::studio_delete(&mut common, &mut it),
                "migrate" => args_studio::studio_migrate(&mut common, &mut it),
                "list" => args_studio::studio_list(&mut common, &mut it),
                "restore" => args_studio::studio_restore(&mut common, &mut it),
                "-h" | "--help" => Ok((common, Cmd::Help(U_STUDIO))),
                _ => Err(usage(
                    format!("unknown studio subcommand '{sub}'"),
                    U_STUDIO,
                )),
            }
        }
        "halt" => args_studio::halt(&mut common, &mut it),
        "resume" => args_studio::resume(&mut common, &mut it),
        "req" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing req subcommand", U_REQ));
            };
            match sub.as_str() {
                "revise" => args_studio::req_revise(&mut common, &mut it),
                "-h" | "--help" => Ok((common, Cmd::Help(U_REQ))),
                _ => Err(usage(format!("unknown req subcommand '{sub}'"), U_REQ)),
            }
        }
        "plan" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing plan subcommand", U_PLAN));
            };
            match sub.as_str() {
                "request" => {
                    while let Some(arg) = it.next() {
                        if arg == "-h" || arg == "--help" {
                            return Ok((common, Cmd::Help(U_PLAN)));
                        }
                        if common_flag(&mut it, &mut common, &arg, U_PLAN)? {
                            continue;
                        }
                        return Err(usage(format!("unexpected argument '{arg}'"), U_PLAN));
                    }
                    Ok((common, Cmd::PlanRequest))
                }
                "publish" => args_studio::plan_publish(&mut common, &mut it),
                "-h" | "--help" => Ok((common, Cmd::Help(U_PLAN))),
                _ => Err(usage(format!("unknown plan subcommand '{sub}'"), U_PLAN)),
            }
        }
        "task" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing task subcommand", U_TASK));
            };
            match sub.as_str() {
                "new" => args_task::task_new(&mut common, &mut it),
                "supervise" => args_task::task_supervise(&mut common, &mut it),
                "pause" => args_task::task_state(&mut common, &mut it, TaskStateChange::Paused),
                "resume" => args_task::task_state(&mut common, &mut it, TaskStateChange::Resumed),
                "abandon" => {
                    args_task::task_state(&mut common, &mut it, TaskStateChange::Abandoned)
                }
                "takeover" => {
                    args_task::task_state(&mut common, &mut it, TaskStateChange::TakenOver)
                }
                "-h" | "--help" => Ok((common, Cmd::Help(U_TASK))),
                _ => Err(usage(format!("unknown task subcommand '{sub}'"), U_TASK)),
            }
        }
        "dispatch" => args_studio::one_file(&mut common, &mut it, U_DISPATCH, |file| {
            Cmd::Dispatch { file }
        }),
        "report" => args_studio::report(&mut common, &mut it),
        "ask" => args_studio::ask(&mut common, &mut it),
        "tell" => args_studio::tell(&mut common, &mut it),
        "decide" => args_decide::decide(&mut common, &mut it),
        "repo-note" => args_decide::repo_note(&mut common, &mut it),
        "house-rule" => args_hwood::house_rule(&mut common, &mut it),
        "msg" => args_studio::msg(&mut common, &mut it),
        "progress" => args_studio::progress(&mut common, &mut it),
        "cast" => args_task::cast(&mut common, &mut it),
        "priority" => args_task::priority(&mut common, &mut it),
        "reopen" => args_task::person(&mut common, &mut it, U_REOPEN, |person| Cmd::Reopen {
            person,
        }),
        "close" => args_task::person(&mut common, &mut it, U_CLOSE, |person| Cmd::Close {
            person,
        }),
        "restart" => args_task::restart(&mut common, &mut it),
        "recast" => args_task::recast(&mut common, &mut it),
        "approve" => args_task::approve(&mut common, &mut it),
        "attention" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing attention subcommand", U_ATTENTION));
            };
            match sub.as_str() {
                "clear" => args_task::attention_clear(&mut common, &mut it),
                "-h" | "--help" => Ok((common, Cmd::Help(U_ATTENTION))),
                _ => Err(usage(
                    format!("unknown attention subcommand '{sub}'"),
                    U_ATTENTION,
                )),
            }
        }
        "deliver" => args_task::deliver(&mut common, &mut it),
        "verdict" => args_task::verdict(&mut common, &mut it),
        "dispute" => args_task::dispute(&mut common, &mut it),
        "block" => args_task::block(&mut common, &mut it),
        "review" => args_task::review(&mut common, &mut it),
        "finding" => args_task::finding(&mut common, &mut it),
        "correct" => args_task::correct(&mut common, &mut it),
        "status" => args_task::flags_only(&mut common, &mut it, U_STATUS, |json, all, full| {
            Cmd::Status { json, all, full }
        }),
        "records" => args_task::records(&mut common, &mut it),
        "metrics" => args_task::metrics(&mut common, &mut it),
        "digest" => args_task::digest(&mut common, &mut it),
        "scorecard" => args_task::scorecard(&mut common, &mut it),
        "hollywood" => args_hwood::hollywood(&mut common, &mut it),
        "card" => args_hwood::card(&mut common, &mut it),
        "design" => args_design::design(&mut common, &mut it),
        "permit" => match it.next().as_deref() {
            Some("grant") => args_task::permit_grant(&mut common, &mut it),
            Some("list") => args_task::permit_list(&mut common, &mut it),
            Some("log") => args_task::permit_log(&mut common, &mut it),
            Some("revoke") => args_task::permit_revoke(&mut common, &mut it),
            Some("-h" | "--help") => Ok((common, Cmd::Help(crate::args_usage::U_PERMIT))),
            Some(s) => Err(usage(
                format!("unknown permit subcommand '{s}'"),
                crate::args_usage::U_PERMIT,
            )),
            None => Err(usage(
                "missing permit subcommand",
                crate::args_usage::U_PERMIT,
            )),
        },
        "perms" => match it.next().as_deref() {
            Some("revoke") => {
                let id = it
                    .next()
                    .ok_or_else(|| usage("missing <id>", "usage: backlot perms revoke <id>"))?;
                Ok((common, Cmd::PermsRevoke { id }))
            }
            Some("-h" | "--help") => Ok((common, Cmd::Help("usage: backlot perms revoke <id>"))),
            Some(s) => Err(usage(
                format!("unknown perms subcommand '{s}'"),
                "usage: backlot perms revoke <id>",
            )),
            None => Err(usage(
                "missing perms subcommand",
                "usage: backlot perms revoke <id>",
            )),
        },
        "stage" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing stage subcommand", U_STAGE));
            };
            match sub.as_str() {
                "start" => args_studio::common_only(&mut common, &mut it, U_STAGE, Cmd::StageStart),
                "stop" => args_studio::common_only(&mut common, &mut it, U_STAGE, Cmd::StageStop),
                "run" => args_studio::common_only(&mut common, &mut it, U_STAGE, Cmd::StageRun),
                "watch" => args_studio::stage_watch(&mut common, &mut it),
                "service" => args_studio::stage_service(&mut common, &mut it),
                "-h" | "--help" => Ok((common, Cmd::Help(U_STAGE))),
                _ => Err(usage(format!("unknown stage subcommand '{sub}'"), U_STAGE)),
            }
        }
        "machine" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing machine subcommand", U_MACHINE));
            };
            match sub.as_str() {
                "install" => args_studio::machine_install(&mut common, &mut it),
                "-h" | "--help" => Ok((common, Cmd::Help(U_MACHINE))),
                _ => Err(usage(
                    format!("unknown machine subcommand '{sub}'"),
                    U_MACHINE,
                )),
            }
        }
        "server" => {
            let Some(sub) = it.next() else {
                return Err(usage("missing server subcommand", U_SERVER));
            };
            match sub.as_str() {
                "run" => args_studio::common_only(
                    &mut common,
                    &mut it,
                    U_SERVER,
                    Cmd::Server(ServerCmd::Run),
                ),
                "start" => args_studio::common_only(
                    &mut common,
                    &mut it,
                    U_SERVER,
                    Cmd::Server(ServerCmd::Start),
                ),
                "stop" => args_studio::common_only(
                    &mut common,
                    &mut it,
                    U_SERVER,
                    Cmd::Server(ServerCmd::Stop),
                ),
                "adopt" => args_studio::server_adopt(&mut common, &mut it),
                "service" => args_studio::server_service(&mut common, &mut it),
                "-h" | "--help" => Ok((common, Cmd::Help(U_SERVER))),
                _ => Err(usage(
                    format!("unknown server subcommand '{sub}'"),
                    U_SERVER,
                )),
            }
        }
        "guide" => args_studio::guide(&mut common, &mut it),
        "skill" => args_skill::skill(&mut common, &mut it),
        "runners" => args_studio::runners(&mut common, &mut it),
        "repos" => args_studio::repos(&mut common, &mut it),
        "check-run" => crate::args_studio_check::check_run(&mut common, &mut it),
        "artifact" => crate::artifact::parse_args(&mut common, &mut it),
        "evidence" => crate::evidence::parse_args(&mut common, &mut it),
        other => Err(usage(format!("unknown command '{other}'"), U_STATUS)),
    }
}
