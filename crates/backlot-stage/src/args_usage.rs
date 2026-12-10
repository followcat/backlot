//! Every command's `usage:` line — the parsers pass theirs to
//! `args::usage`, which appends `args::COMMON`.

pub(crate) const U_STUDIO: &str = "usage: backlot studio new --title <t> (--repo <path> | --member [<name>=]<path>[#<ref>]... | --new-repo <name>[#<branch>]...) --cast <file.toml> [--ask <text> | --ask-file <f>] [--mode standard|experimental] [--kind fix|feature|investigate|review] [--machine <name>] [--install] [--dry-run]\n       backlot studio new --interactive [--title <t>] [--repo <path>] [--cast <file.toml>] [--ask <text> | --ask-file <f>] [--mode standard|experimental] [--kind fix|feature|investigate|review] [--machine <name>] [--install]\n       backlot studio kind --kind fix|feature|investigate|review --reason <r>\n       backlot studio cast show [--json]\n       backlot studio cast set --file <file.toml> [--dry-run] [--json]\n       backlot studio member add (--member <spec> | --new-repo <spec>) --reason <r> [--repo-name <name>] [--dry-run] [--json]\n       backlot studio check add --name <n> --run <cmd> [--timeout <s>] [--expect <re>] [--min-matches <k>] [--preflight]\n       backlot studio check remove --name <n>\n       backlot studio coach --mute | --unmute [--reason <r>]\n       backlot studio finish [--reason <r>] [--force]\n       backlot studio reopen [--reason <r>]\n       backlot studio hold [--reason <r>]\n       backlot studio unhold\n       backlot studio park [--reason <r>]\n       backlot studio unpark [--reason <r>]\n       backlot studio prune [<studio> | --all-finished] [--dry-run] [--force]\n       backlot studio delete [<studio>] [--dry-run] [--force] [--json]\n       backlot studio migrate [<studio> | --all] [--dry-run]\n       backlot studio list [--json] [--archived]\n       backlot studio restore <archived-name> [--name <new-name>] [--dry-run]\n  studio new needs a name matching [a-z0-9_-]{1,16}; --dry-run notes runners\n  where worktree matches standard. --member joins an existing git repository\n  (at HEAD or #<ref>, fetching <remote>/<b>) into studios/<studio>/workspace/;\n  --new-repo creates an empty git repository (default branch main) there.\n  --machine <name> places the studio's role terminals on another machine (B4,\n  in progress); --install pushes backlot onto it before creating\n  the studio; it runs locally, not over --server/--remote, and cannot combine\n  with --member/--new-repo. reopen brings a finished studio back for recasts,\n  cast changes and new tasks; it is the person's command.";
pub(crate) const U_MACHINE: &str = "usage: backlot machine install <machine>";
pub(crate) const U_STUDIO_CAST: &str = "usage: backlot studio cast show [--json]\n       backlot --remote <host> studio cast show [--json]\n       backlot studio cast set --file <file.toml> [--dry-run] [--json]\n  studio cast changes a studio's cast after it started: the cast file given to\n  `studio new` only initializes it. `show` prints the effective cast as a cast\n  file; `set` validates a cast file with `studio new --dry-run`'s runnable rules\n  (the roots, the effort and cline-model rules, positive limits, and caps that\n  still seat the fixed roles) and, unless --dry-run, records it. A fixed role\n  whose identity changes is recast the same way `backlot recast` does. Live\n  actors keep running; new limits apply to the next start; new checks run on the\n  next delivery. `set` does not run over --remote. A role terminal is\n  refused; a finished studio needs reopen or restore first.";
pub(crate) const U_STUDIO_CHECK: &str = "usage: backlot studio check add --name <n> --run <cmd> [--timeout <s>] [--expect <re>] [--min-matches <k>] [--preflight]\n       backlot studio check remove --name <n>\n  User-only: add or remove one stage check in `studio.cast`. Checks added\n  here survive later opening-design re-signings.";
pub(crate) const U_STUDIO_LIST: &str = "usage: backlot studio list [--json] [--archived]\n       backlot --remote <host> studio list [--json] [--archived]\n  studio list reads the local state directory (every local core) by default.\n  --archived lists the ledgers under archive/ instead — name, stamp, repo and\n  last requirement title — and `studio restore <archived-name>` brings one back.\n  --remote <host> lists the studios on <host>, for example\n  `backlot --remote host-b studio list`.";
pub(crate) const U_REQ: &str = "usage: backlot req revise (--file <f> | --stdin) --summary <s>";
pub(crate) const U_PLAN: &str =
    "usage: backlot plan request | publish --kind plan|acceptance --file <f>";
pub(crate) const U_DISPATCH: &str = "usage: backlot dispatch --file <f>";
pub(crate) const U_REPORT: &str = "usage: backlot report --node <n> --file <f>\n       backlot report show --studio <s> --file <relpath>";
pub(crate) const U_ASK: &str = "usage: backlot ask --file <f>
       backlot ask acknowledged --person <role> --target <seq>\n       backlot ask --run [--cwd <dir>] [--why <text>] (-- <prog> <args...> | \"<cmd>\")\n       backlot ask --remote <host>[,<host>] [--why <text>]
       backlot ask --prompt <role> --advise allow|deny --why <text>";
pub(crate) const U_TELL: &str = "usage: backlot tell <role> (--file <f> | --text <msg> | --stdin) [--ask | --note]\n       backlot tell hollywood (\"<text>\" | --text <msg> | --stdin) [--about <studio>]";
pub(crate) const U_DECIDE: &str = "usage: backlot decide --id AD-<n> --file <path> [--supersedes AD-<m>] [--notify <roles>|active-actors]";
pub(crate) const U_REPO_NOTE: &str = "usage: backlot repo-note propose --id <slug> --text <text> --why <reason> [--member <name> | --repo <path>]\n       backlot repo-note show [--member <name> | --repo <path>]\n       backlot repo-note remove --id <slug> [--member <name> | --repo <path>]";
pub(crate) const U_HOUSE_RULE: &str = "usage: backlot house-rule list [--json]\n       backlot house-rule show <id> [--json]\n       backlot house-rule disable|enable|remove <id>";
pub(crate) const U_MSG: &str = "usage: backlot msg show <seq> [--json]\n       backlot --remote <host> msg show <seq> [--json]";
pub(crate) const U_PROGRESS: &str = "usage: backlot progress [--kind finding|decision|milestone] (<line> | --file <f> | --text <msg> | --stdin)";
pub(crate) const U_TASK: &str = "usage: backlot task new --title <t> --kind <k> --acceptance-file <f> [--depends-on <id>...] [--supervised]\n       backlot task supervise --task <id>\n       backlot task pause|resume|abandon|takeover --task <id> --reason <r>";
pub(crate) const U_CAST: &str = "usage: backlot cast --task <id> --actor <name> [--reason <r>] [--priority low|normal|high] [--readonly]\n       backlot cast --task <id> --suggest [--json]";
pub(crate) const U_PRIORITY: &str = "usage: backlot priority --task <id> --level low|normal|high";
pub(crate) const U_REOPEN: &str = "usage: backlot reopen --person <role key>";
pub(crate) const U_CLOSE: &str = "usage: backlot close --person <role key>\n  close releases a held person (reopen's undo). The producer, director and writer\n  are fixed seats: restart one, or finish the studio.";
pub(crate) const U_RESTART: &str = "usage: backlot restart --person <role key> [--fresh] [--reason <r>]\n  restart stops the person's terminal and launches it again under the same\n  identity. It resumes the recorded session when the runner supports resume by\n  id; --fresh starts a new session with the role's prompt.";
pub(crate) const U_RECAST: &str = "usage: backlot recast --person producer|director|writer | actor-<task>-c<n>\n       --runner <r> --model <m> [--effort <e>]\n       [--permission-profile standard|worktree|readonly] [--reason <r>] [--studio <s>]\n  A fixed role swaps the agent that plays it; an actor key swaps the actor on its\n  task (its newest cast's key). Either way the terminal name and the work area\n  stay, the conversation is new, and the task's deliveries and budget stay.";
pub(crate) const U_APPROVE: &str =
    "usage: backlot approve --person <role key> --decision allow|deny [--scope once|role|studio]";
pub(crate) const U_ATTENTION: &str = "usage: backlot attention clear <seq>";
pub(crate) const U_DELIVER: &str = "usage: backlot deliver [--commits A..B] --report <f|-> [--check name=pass|fail...]\n       [--tokens-in <n>] [--tokens-out <n>] [--cache-read-tokens <n>] [--cost-usd <d>]";
pub(crate) const U_VERDICT: &str = "usage: backlot verdict [--task <id>] --verdict pass|changes-requested --report <f|-> [--findings <file.json>]\n       [--tokens-in <n>] [--tokens-out <n>] [--cache-read-tokens <n>] [--cost-usd <d>]";
pub(crate) const U_DISPUTE: &str = "usage: backlot dispute --task <id> --reason <r>";
pub(crate) const U_BLOCK: &str = "usage: backlot block --reason <r>";
pub(crate) const U_REVIEW: &str = "usage: backlot review --task <id> --delivery <n> --verdict \
accepted|partially-accepted|changes-requested|blocked --conclusion <text> \
[--findings <f.json>] [--upstream-changes <f.json>]";
pub(crate) const U_FINDING: &str =
    "usage: backlot finding --task <id> --delivery <n> --findings <file.json>";
pub(crate) const U_CORRECT: &str =
    "usage: backlot correct --event <seq> --reason <r> --set <key=value> [--set ...]";
pub(crate) const U_STATUS: &str = "usage: backlot status [--studio <name>] [--all] [--json [--full]]\n       backlot --remote <host> status [--studio <name>] [--all] [--json [--full]]";
pub(crate) const U_RECORDS: &str = "usage: backlot records [--studio <name>] [--all] [--kind <task_kind>] [--json]\n       backlot --remote <host> records [--studio <name>] [--all] [--kind <task_kind>] [--json]";
pub(crate) const U_METRICS: &str =
    "usage: backlot metrics [--studio <id> | --all] [--since <dur>] [--json]";
pub(crate) const U_DIGEST: &str =
    "usage: backlot digest [--studio <id> | --all] [--since <dur>] [--format md|json]";
pub(crate) const U_SCORECARD: &str = "usage: backlot scorecard [--studio <id>] [--json]";
pub(crate) const U_STAGE: &str = "usage: backlot stage start|stop [--session <s>] [--remote <t>]\n       backlot stage run\n       backlot stage watch [--target <hc-terminal>] [--restart]\n       backlot stage service [--print | --write] [--session <s>]";
pub(crate) const U_SERVER: &str = "usage: backlot server run [--session <s>]\n       backlot server start|stop [--session <s>] [--remote <t>]\n       backlot server adopt [--dry-run] [--stop-stages] [--core <id>]\n       backlot server service [--print | --write] [--session <s>]";
pub(crate) const U_STUDIO_KIND: &str = "usage: backlot studio kind --kind fix|feature|investigate|review --reason <r>\n  The person or the producer records or changes the studio's kind; the producer\n  chooses it without asking and names it in its next briefing.";
pub(crate) const U_HALT: &str = "usage: backlot halt --reason <text>";
pub(crate) const U_RESUME: &str = "usage: backlot resume [--note <text>] [--false-positive]";
pub(crate) const U_GUIDE: &str = "usage: backlot guide [<topic>] [--grep <word>] [--full] — backlot's own docs, compiled into the binary (no studio, no disk search); a large topic prints an outline unless --full";
pub(crate) const U_SKILL: &str = "usage: backlot skill install [--agent <name>[,…]] [--dry-run] [--force]\n       backlot skill status [--json]\n       backlot skill show\n       backlot skill uninstall\n  The skill is the Agent Skills file backlot ships — installed as\n  <dir>/backlot/SKILL.md for claude-code, codex, cline, pi, cursor, devin,\n  command-code, opencode, antigravity and gemini-cli. A copy carries\n  metadata.generated-by and is refreshed when a new backlot starts; a file\n  without it is left alone unless --force.";
pub(crate) const U_RUNNERS: &str = "usage: backlot runners [--json]";
pub(crate) const U_REPOS: &str = "usage: backlot repos [--json] [--from <dir>] [--all]\n       dot-directories stay hidden unless --all is given";
pub(crate) const U_DESIGN: &str = "usage: backlot design open [--req <v>] [--suggest-skip [--reason <r>]]\n       backlot design write --slot <proposal|buildability|summary> --file <p> [--refs <seq>[,<seq>...]] [--question <json|@file>...] [--questions-file <p>] [--checks-file <toml>]\n       backlot design supplement --file <p> --refs <seq>[,<seq>...]\n       backlot design note --from user (--text <t> | --file <p> | --stdin)\n       backlot design next\n       backlot design sign [--skip [--reason <r>]] [--note <t>] [--no-checks] [--as user]\n       backlot design show [--version <n>] [--round <r>] [--json]";

/// `permit` — remembered grants.
pub const U_PERMIT: &str = "usage: backlot permit grant --person <role> --path <abs-path> --reason <r> | backlot permit list [--role <role>] [--json] | backlot permit log --role <role> [--json] | backlot permit revoke --id <id>";

/// `check-run` — run declared `[[checks]]` in the caller's work area.
pub(crate) const U_CHECK_RUN: &str = "usage: backlot check-run [<name> [-- <subset_args>...]]\n\nRun the studio's declared [[checks]] (all in declared order, or one named check\noptionally narrowed with POSIX-quoted subset arguments after `--`) in your current\nwork area. Prints a short summary (at most 6 KB per check) and saves each raw log.\nRecords nothing in events.jsonl. Arbitrary commands without a check name (-- <cmd>)\nare not supported.";
