---
name: backlot
description: Drive backlot studios — the coding agents a person directs like a film cast. Use when the person asks about their studios, roles, Hollywood, the stage, tasks, deliveries or reviews, or wants a studio started, told, asked, checked or finished.
---

# backlot

backlot is a terminal client for the `hc` multiplexer with a studio layer. A studio is one
requirement worked by a cast of agent CLIs: a producer you talk to, a director who splits,
reviews and integrates the work, a writer who plans, actors who do the tasks, and an optional supervisor who answers hard consults. An
append-only ledger records every step, and talking never moves a task — a `backlot` command does.

## Find the studio

```sh
backlot studio list
backlot --session work studio list
backlot --server host-a studio list
backlot --remote host-a studio list
```

`--session <s>` reads another core's state on this machine. `--server <host>[/<session>]`
reaches a backlot server on another machine, `--remote <host>` reads that machine's studios
over `ssh`. Most commands take the same flags, plus `--studio <name>` (or `BACKLOT_STUDIO`).

## Identify yourself

Before your first write, tell the ledger which agent you are:

```sh
BACKLOT_VIA=claude-code backlot tell producer --text "Please add search." --studio acme-shop --as user
```

`BACKLOT_VIA=<agent>` or `--via <agent>` records `agent:<agent>` on events you write
`--as user`; the records then read `user (via claude-code)`. Use the agent that is actually
running you: `claude-code`, `codex`, `cursor`, `devin`, `command-code`, `opencode`, or a
similar lowercase name matching `[a-z0-9-]{1,32}`.

**Always act `--as user`.** Never pass `--as <role>` or an actor key, and never run a role's
verbs: a role's work belongs in that role's own terminal, and running it from outside forges
that role. To get a role's work done, `tell` that role.

**Inside a studio role, this skill is not yours.** If `BACKLOT_ROLE` is set, you are one of the
studio's roles or Hollywood. Follow your role prompt and act as that role. backlot refuses
`--as user` from a role terminal, so read this skill only as a command reference.

## Read before you act

```sh
backlot status --studio acme-shop --json
backlot records --studio acme-shop
backlot msg show 3 --studio acme-shop
backlot guide
backlot guide agents
```

`status` shows the requirement, parked state, every task and the `next:` steps still owed; `records` shows
what each actor delivered and how reviews went; `msg show <seq>` prints one recorded message,
ask, design note or report. `backlot guide <topic>` prints the installed version's own docs.

`status` prints a compact active summary by default; `backlot status --full` restores every task,
plan, report and closed role. A `[backlot]` wake, digest or nudge carries a
`## Studio delta (since #<prev_seq>)` block — act from it instead of running `backlot status` on wake.


A studio with nothing in flight parks itself after its cast's idle time: producer and director close, and a message to one wakes only that role with its session intact. Parking is normal; do not unpark just to inspect a studio.

## Act

Only what the person does — every one `--as user`:

```sh
backlot studio new --studio acme-shop --title "Shop" --repo /home/user/acme-shop --cast /home/user/cast.toml --ask "Build the checkout flow" --dry-run --as user
backlot studio new --studio acme-shop --title "Shop" --member web=/home/user/acme-web --member api=/home/user/acme-api#origin/dev --new-repo docs --cast /home/user/cast.toml --ask-file /home/user/ask.md --dry-run --as user
backlot stage start --as user
backlot tell producer --text "Please add search." --studio acme-shop --as user
backlot tell director --file /home/user/note.md --studio acme-shop --as user
backlot req revise --file /home/user/req-v2.md --summary "second version" --studio acme-shop --as user
backlot priority --task t1 --level high --studio acme-shop --as user
backlot task pause --task t1 --reason "waiting on design" --studio acme-shop --as user
backlot task resume --task t1 --reason "design settled" --studio acme-shop --as user
backlot task takeover --task t1 --reason "the actor is stuck" --studio acme-shop --as user
backlot task abandon --task t1 --reason "no longer needed" --studio acme-shop --as user
backlot studio hold --studio acme-shop --reason "keep it for now" --as user
backlot studio unhold --studio acme-shop --as user
backlot studio park --studio acme-shop --reason "offline for now" --as user
backlot studio unpark --studio acme-shop --reason "work resumed" --as user
backlot studio member add --member api=/home/user/acme-api --reason "add the API repository" --studio acme-shop --as user
```

Run `studio new` without `--dry-run` only when the person asked for that studio. `--ask`
queues the person's first message; `--dry-run` validates and records nothing. A studio's
binding is chosen when it is created: use `--member [<name>=]<path>[#<ref>]` when the work may
span repositories, even with one first repository. Each member joins as a worktree (at
`<remote>/<branch>` when given), `--new-repo <name>` creates an empty one, and a person can add
one repository later with `studio member add`. In a multi-repository studio, name the member on
every outward push or PR: `git -C <member> …` in the command, or `backlot ask --run --cwd <member> …`;
a bare push from the workspace root is refused. A role's verbs
— `task new`, `cast`, `plan publish`, `dispatch`, `deliver`, `review`, `ask` — are that
role's own work: `tell` the role and let it run them in its terminal.

## Person-only

These refuse every non-person caller. Run one only when the person asked for **that action**
in this conversation, and say the exact command before running it. Otherwise prepare the
file, a dry-run command or the card request text, and tell the person.

<!-- person-only:start -->
- Apply or cancel cards (`backlot card apply c<n>`, `backlot card cancel c<n>`).
- Change your studio cast or recast a role or actor: propose a `cast` or `recast` card from your studio role; the person applies it. `studio cast set` without a card is the person's own command. Restarting Hollywood is person-only.
- Add or remove studio checks (`backlot studio check add --name <n> --run <r>`, `backlot studio check remove --name <n>`).
- Add a repository to a workspace studio, or continue a finished single-repository studio with another repository (`backlot studio member add --member /home/user/repo --reason <r>`; use `--new-repo <name>` to create it).
- Mute or unmute Hollywood coaching on a studio (`backlot studio coach --mute --reason <r>`, `backlot studio coach --unmute`).
- Sign off or skip opening design (`backlot design sign`, including `--skip` and `--no-checks`).
- Finish or reopen your studio with a `finish-studio`/`reopen-studio` card (`--as producer`); deleting or restoring a studio stays a person-only command (`backlot studio delete`, `backlot studio restore <archived-name>`).
- Configure, switch, or cancel Hollywood setup (`backlot hollywood setup --runner <r> --model <m>`, `backlot hollywood switch --status` or `--cancel`).
- Answer permission prompts (`backlot approve --person <role> --decision allow`, or `deny`) — answering a prompt is the person's alone on every path (`--scope once|role|studio`); a role may only attach prompt-linked advice.
- Accept a delivery while declared `[[checks]]` still have no recorded run (`backlot review --task <task> --delivery 1 --verdict accepted --conclusion <r>`).
- List or revoke remembered permissions (`backlot permit list`, `backlot permit revoke --id <id>`).
- Start, stop, adopt, or manage the server (`backlot server start`, `run`, `stop`, `adopt`, `service`).
- Install or update backlot on a machine (`backlot machine install <machine>`).
- Show or remove approved repository notes directly (`backlot repo-note show`, `backlot repo-note remove --id <n>`; propose notes with `backlot repo-note propose --id <n> --text <r> --why <r>`).
- Modify approved house rules (`backlot house-rule disable <n>`, `backlot house-rule enable <n>`, `backlot house-rule remove <n>`; anyone may read with `backlot house-rule list`, `backlot house-rule show <n>`).
- Acknowledge a user ask (`backlot ask acknowledged --person <role> --target <seq>`).
- Protected-branch, default-branch, tag, unrecorded/new-remote, `--all`/`--branches`/glob/matching/detached git pushes and `gh pr create` (prepare a user card with `backlot ask --run --why <r> -- git push`), plus `gh pr merge` in its pinned form only (raise a user card with `backlot ask --run --why <r> -- gh pr merge ...`, written as `gh pr merge <number> -R <owner>/<repo> --match-head-commit <sha>`; `--admin`, `--auto` and `--delete-branch` are refused), and hard-refused outward commands (force/delete/mirror pushes, other mutating `gh`, `hc` control, sockets/daemons, `npm publish`/`cargo publish`). Connections to a new host (`ssh`, `scp`, remote `rsync`) need the person's one-time connection card per role (`backlot ask --remote <host> --why <r>`); tunnels, port forwarding, `ProxyCommand`, and background masters stay refused.
<!-- person-only:end -->

## Never

- Act as a role: always `--as user`, never `--as <role>` or an actor key, and never run a role's
  verbs (`task new`, `cast`, `plan publish`, `dispatch`, `deliver`, `review`, `ask`). Tell the
  role instead.
- Answer a role's permission prompt or apply, cancel or withdraw a card unless the person asked
  for that in this conversation.
- Kill a process, restart the hc server, or stop the stage to get unstuck.
- Edit the ledger or any state file under the state directory by hand.
- Change an agent's model with `/model` or by editing the cast file directly.
- Guess a requirement, a repository path or a model id the person did not give you.

## More

`backlot guide <topic>` prints the docs of the installed version. Topics: `agents`, `design`,
`guide`, `hollywood`, `ledger`, `limits`, `metrics`, `panel`, `plan`, `progress`, `requests`,
`requirements`, `runners`, `server`, `testing`. `backlot guide --grep <word>` searches them all.

## Consulting the supervisor

When the studio has a supervisor and you are stuck after one real attempt, write the task, commit range, what you tried and what you need, then run `backlot tell supervisor --file <file> --as user`. Actor consults add `--task <task>`, are capped by the cast's `consult_cap`, and copy the director. The supervisor answers with a source-linked `consult-answer`.

## Review, supervision, and rework discipline

- **Linear `d >= 2` rework commits:** append commits on top of prior delivery commits (`d(n-1)..dn`); never amend, rebase, or rewrite delivered commits.
- **Scoped `d >= 2` delta review:** directors scope rework review to `Rework delta`, open findings, and touched callers/siblings; use the `Fast path: director already accepted` cue when present.
- **No post-accept polling:** after accepting a supervised delivery, do not poll `backlot status` — wait for the `supervision-passed` or `supervision` notice.
- **Supervisor audit evidence & sampling:** scoped `d >= 2` delta re-audit applies only when `d - 1` had a prior supervision audit (first supervision audits on `d >= 2` review the full delivery commit range while still using `Stage-verified evidence (factual)` and `checks/*.log`); trust passing `task.checked` (`checks/*.log`) plus diff test hunks instead of re-running whole suites; run targeted read-only commands only for gaps/hypotheses; read 100% of security, guard, permit, ledger, CLI, concurrency, and acceptance hunks; on `>= 5` repetitive fixture hunks read `>= 2` representative plus boundary cases and note the sampling in `--report`; audits run the 4-step execution template and call/step budget (`<= 18` tools, `<= 6` steps) and never `read_file` a full passing `checks/*.log`.
- **Accept with follow-ups (Direction C):** a director accepting with only `low`-severity polish records 1–3 items across at most 2 files via `backlot review --task <task> --delivery 1 --verdict accepted --conclusion <r> --follow-ups <file>`; the stage spawns one `low`-priority `<task>-fu<n>` task only when final acceptance lands (an independent audit never sees the director's items), and an auditor's own `low` polish goes through `backlot verdict --verdict pass --report <file> --follow-ups <file>`.
- **File-backed check runs:** `backlot check-run` prints a one-line `PASS` summary with the saved log path (a concise excerpt on `FAIL`); pass `--verbose` for the full tail.
- **Filtered check subsets:** `backlot check-run <name> -- <subset>` scopes a declared check to targeted files or tests; direct worktree test/lint/type-check runners auto-allow only when `verify_auto_allow = true`.
- **Delivery report template (`<= 20` lines):** Every internal report — delivery report, review conclusion, wave or node report, tell, progress, stage notice — opens with one or two plain-language sentences saying what behavior changed, what now happens, and what the reader should do, before any ids, file paths or commit SHAs. Write a ledger citation as `Binding: #<seq> (one sentence on what it decided)`, never as a bare number, and explain every id or abbreviation the first time it appears. The template keeps `1. Changes & commit range` — open with that behavior-first opening — `2. Checks & targeted tests run`, `3. Risks / edge cases`. The supervision audit brief inlines at most `25` lines / `1,500` bytes of the report and points to the full archived report path.
- **Role scratch dir (`$ROLE_SCRATCH_DIR`):** throwaway files and scratch `git init` repos go under `$ROLE_SCRATCH_DIR` (`<role_dir>/scratch`), not in `{work}`.
- **Actionable refusals & `N = 3` loop breaker:** read every refusal's `Allowed alternatives:` line, never escalate via `ask` unless a refusal explicitly says `ask with backlot ask`, and stop immediately with zero further tool calls on `STOP: refused 3 times` (one `looping` attention is raised to the reviewer).
