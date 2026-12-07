### Command reference

Generated from the CLI's own usage strings. Use it; run `backlot --help`
only for a command it does not list. Read-only anywhere: `backlot help`,
`backlot <command> --help`.

- `backlot status [--studio <name>] [--all] [--json [--full]]`
  flags: --studio --all --json --full

- `backlot records [--studio <name>] [--all] [--kind <task_kind>] [--json]`
  flags: --studio --all --kind --json

- `backlot msg show <seq> [--json]`
  flags: --json

- `backlot report show --studio <s> --file <relpath>`
  flags: --studio --file

- `backlot scorecard [--studio <id>] [--json]`
  flags: --studio --json

- `backlot design show [--version <n>] [--round <r>] [--json]`
  flags: --version --round --json

- `backlot tell producer (--file <f> | --text <msg> | --stdin)`
  flags: --file --text --stdin

- `backlot progress [--kind finding|decision|milestone] (<line> | --file <f> | --text <msg> | --stdin)`
  flags: --kind --file --text --stdin

- `backlot studio new --title <t> (--repo <path> | --member [<name>=]<path>[#<ref>]... | --new-repo <name>[#<branch>]...) --cast <file.toml> [--ask <text> | --ask-file <f>] [--mode standard|experimental] [--kind fix|feature|investigate|review] [--machine <name>] [--dry-run]`
  flags: --title --repo --member --new-repo --cast --ask --ask-file --mode --kind --machine --dry-run

- `backlot studio cast set --file <file.toml> [--dry-run] [--json]`
  flags: --file --dry-run --json

- `backlot studio hold [--reason <r>]`
  flags: --reason

- `backlot studio unhold`

- `backlot studio park [--reason <r>]`
  flags: --reason

- `backlot studio unpark [--reason <r>]`
  flags: --reason

- `backlot hollywood propose <action> [--studio <s>] [--task <t>] [--person <role>] [--level low|normal|high] [--runner <r>] [--model <m>] [--effort <e>] [--title <t>] [--repo <path>] [--member [<name>=]<path>[#<ref>]] [--new-repo <name>[#<branch>]] [--id <slug>] [--text <text>] [--op add|update|retire] [--roles <roles>] [--kinds <kinds>] [--cast <f>] [--brief <f>] [--fresh] [--file <f>] [--answers <seqs>] --why <line>`
  flags: --studio --task --person --level --runner --model --effort --title --repo --member --new-repo --id --text --op --roles --kinds --cast --brief --fresh --file --answers --why
  actions: studio-new | close | reopen | reopen-studio | finish-studio | priority | pause | resume | abandon | recast | restart | cast | setup | repo-note | house-rule
  example (`propose setup`): `backlot hollywood propose setup --runner claude --model claude-opus-5-5 --effort xhigh --why "switch agent"`
  examples: `propose restart --studio <s> --person <key> [--fresh] --why "stuck"`,
  `propose cast --studio <s> --file drafts/<studio>/cast.toml --why "cheaper actors"`

- `backlot hollywood report "<headline>" [--ask] [--body <f>] [--answers <seqs>]`
  flags: --ask --body --answers

- `backlot hollywood withdraw <card> --reason <text>`
  flags: --reason

- `backlot hollywood coach --studio <s> --to producer|director|writer --about <seq> --signal <name> (--text <t> | --file <f> | --stdin)`
  flags: --studio --to --about --signal --text --file --stdin

- `backlot house-rule list [--json]`
  flags: --json

- `backlot house-rule show <id> [--json]`
  flags: --json

- `backlot guide [<topic>] [--grep <word>] [--full] — backlot's own docs, compiled into the binary (no studio, no disk search); a large topic prints an outline unless --full`
  flags: --grep --full

### Scoped person lines

         A person line that starts with `[<studio>]` is the person's request about that studio: act on that studio and propose cards with that `--studio`. A line without the prefix is general — new studios, cross-studio questions, or Hollywood itself. When a scoped line clearly names a different studio, ask the person rather than guess.
