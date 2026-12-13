//! Code-derived list of person-only commands, flags, and outward actions
//! rendered into the producer, director, and writer prompts.

#[cfg(test)]
use crate::proc_guard::CliVerb;

/// Shared rule included in prompts ahead of the derived list.
pub(crate) const PERSON_ONLY_RULE: &str = "For an action a card carries (cast, recast, restart, pause, resume, priority, close, reopen, finish), propose the card for your own studio with `backlot hollywood propose cast --studio <s> --file <file> --why <line> --as producer`; the person applies it. For anything else, prepare the file and a dry run and tell the person.";

/// Source guard categories behind the prompt's person-only actions list.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GuardKind {
    CardMutate,
    PermsRevoke,
    ServerControl,
    MachineInstall,
    HollywoodControl,
    DesignSign,
    StudioCheck,
    StudioMember,
    StudioCoach,
    RepoNoteAdmin,
    HouseRuleAdmin,
    Approve,
    StudioCastAndRecast,
    StudioLifecycle,
    AskAcknowledge,
    ReviewMissingChecks,
    OutwardCardAndRefused,
}

#[cfg(test)]
impl GuardKind {
    /// Exhaustive mapping from every `CliVerb` gate to its prompt entry so
    /// adding a new CLI gate forces updating `ENTRIES` too.
    pub(crate) const fn from_cli_verb(verb: CliVerb<'_>) -> Self {
        match verb {
            CliVerb::CardMutate => Self::CardMutate,
            CliVerb::PermsRevoke => Self::PermsRevoke,
            CliVerb::ServerControl => Self::ServerControl,
            CliVerb::MachineInstall => Self::MachineInstall,
            CliVerb::HollywoodControl => Self::HollywoodControl,
            CliVerb::DesignSign => Self::DesignSign,
            CliVerb::StudioCheck => Self::StudioCheck,
            CliVerb::StudioMember => Self::StudioMember,
            CliVerb::StudioCoach => Self::StudioCoach,
            CliVerb::RepoNoteAdmin => Self::RepoNoteAdmin,
            CliVerb::HouseRuleAdmin => Self::HouseRuleAdmin,
            CliVerb::Approve { .. } => Self::Approve,
        }
    }
}

/// One bullet in the rendered `## Person-only actions` prompt section.
pub(crate) struct PersonOnlyEntry {
    #[cfg_attr(not(test), allow(dead_code))]
    pub kind: GuardKind,
    pub bullet: &'static str,
}

/// Derived from `proc_guard::CliVerb`, `roles.rs`, `commands.rs`, `verbs.rs`,
/// `verbs_design.rs`, `verbs_hwood.rs`, `hwood.rs`, `hwood_answers.rs`,
/// `hsetup.rs`, `hswitch_verbs.rs`, `delete.rs`, `restore.rs`, `studio_check.rs`,
/// `validate.rs`, `guard_git_push.rs`, and `guard_rules.rs`.
pub(crate) const ENTRIES: &[PersonOnlyEntry] = &[
    PersonOnlyEntry {
        kind: GuardKind::CardMutate,
        bullet: "Apply or cancel cards (`backlot card apply c<n>`, `backlot card cancel c<n>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::StudioCastAndRecast,
        bullet: "Change your studio cast or recast a role or actor: propose a `cast` or `recast` card from your studio role; the person applies it. `studio cast set` without a card is the person's own command. Restarting Hollywood is person-only.",
    },
    PersonOnlyEntry {
        kind: GuardKind::StudioCheck,
        bullet: "Add or remove studio checks (`backlot studio check add --name <n> --run <r>`, `backlot studio check remove --name <n>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::StudioMember,
        bullet: "Add a repository to a workspace studio, or continue a finished single-repository studio with another repository (`backlot studio member add --member /home/user/repo --reason <r>`; use `--new-repo <name>` to create it).",
    },
    PersonOnlyEntry {
        kind: GuardKind::StudioCoach,
        bullet: "Mute or unmute Hollywood coaching on a studio (`backlot studio coach --mute --reason <r>`, `backlot studio coach --unmute`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::DesignSign,
        bullet: "Sign off or skip opening design (`backlot design sign`, including `--skip` and `--no-checks`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::StudioLifecycle,
        bullet: "Finish or reopen your studio with a `finish-studio`/`reopen-studio` card (`--as producer`); deleting or restoring a studio stays a person-only command (`backlot studio delete`, `backlot studio restore <archived-name>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::HollywoodControl,
        bullet: "Configure, switch, or cancel Hollywood setup (`backlot hollywood setup --runner <r> --model <m>`, `backlot hollywood switch --status` or `--cancel`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::Approve,
        bullet: "Answer permission prompts (`backlot approve --person <role> --decision allow`, or `deny`) — answering a prompt is the person's alone on every path (`--scope once|role|studio`); a role may only attach prompt-linked advice.",
    },
    PersonOnlyEntry {
        kind: GuardKind::ReviewMissingChecks,
        bullet: "Accept a delivery while declared `[[checks]]` still have no recorded run (`backlot review --task <task> --delivery 1 --verdict accepted --conclusion <r>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::PermsRevoke,
        bullet: "List or revoke remembered permissions (`backlot permit list`, `backlot permit revoke --id <id>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::ServerControl,
        bullet: "Start, stop, adopt, or manage the server (`backlot server start`, `run`, `stop`, `adopt`, `service`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::MachineInstall,
        bullet: "Install or update backlot on a machine (`backlot machine install <machine>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::RepoNoteAdmin,
        bullet: "Show or remove approved repository notes directly (`backlot repo-note show`, `backlot repo-note remove --id <n>`; propose notes with `backlot repo-note propose --id <n> --text <r> --why <r>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::HouseRuleAdmin,
        bullet: "Modify approved house rules (`backlot house-rule disable <n>`, `backlot house-rule enable <n>`, `backlot house-rule remove <n>`; anyone may read with `backlot house-rule list`, `backlot house-rule show <n>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::AskAcknowledge,
        bullet: "Acknowledge a user ask (`backlot ask acknowledged --person <role> --target <seq>`).",
    },
    PersonOnlyEntry {
        kind: GuardKind::OutwardCardAndRefused,
        bullet: "Protected-branch, default-branch, tag, unrecorded/new-remote, `--all`/`--branches`/glob/matching/detached git pushes and `gh pr create` (prepare a user card with `backlot ask --run --why <r> -- git push`), plus `gh pr merge` in its pinned form only (raise a user card with `backlot ask --run --why <r> -- gh pr merge ...`, written as `gh pr merge <number> -R <owner>/<repo> --match-head-commit <sha>`; `--admin`, `--auto` and `--delete-branch` are refused), and hard-refused outward commands (force/delete/mirror pushes, other mutating `gh`, `hc` control, sockets/daemons, `npm publish`/`cargo publish`). Connections to a new host (`ssh`, `scp`, remote `rsync`) need the person's one-time connection card per role (`backlot ask --remote <host> --why <r>`); tunnels, port forwarding, `ProxyCommand`, and background masters stay refused.",
    },
];

/// Render the Markdown section spliced into `producer.md`, `director.md`, and `writer.md`.
///
/// When `design_gate` is false, the studio does not have opening-design turns, so
/// `DesignSign` is omitted to avoid leaking `backlot design` commands into non-gate prompts.
pub(crate) fn rendered_section(design_gate: bool) -> String {
    let mut out = format!(
        "## Person-only actions\n\n\
         These actions refuse every non-person caller — never try to work around\n\
         them or stall waiting on them; {PERSON_ONLY_RULE}:\n\n"
    );
    for entry in ENTRIES {
        if !design_gate && entry.kind == GuardKind::DesignSign {
            continue;
        }
        out.push_str("- ");
        out.push_str(entry.bullet);
        out.push('\n');
    }
    out.trim_end().to_string()
}
