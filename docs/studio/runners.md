# Runners

A runner is a coding agent CLI that can fill a role. An adapter holds what differs between them: how to launch one with
a chosen model and thinking depth, how to resume it, and how to read its screen.

Measured on 2026-11-09 with real launches in an isolated hc session, unless a cell says otherwise; cursor-agent was
measured on 2026-11-11, cmd on 2026-11-13 (hooks measured on 1.93.0 on 2026-11-24), Devin hooks on 3000.14.30821 on 2026-11-24, cline on 2026-11-17, agy 1.5.16 on 2026-11-24, omp 19.4.1 on 2026-12-03 (upgraded to omp 19.4.7+ with native OSC 7501, `--session-id`, `omp-guard.js`, `omp-config.yml` compaction, and `ctx.ui.confirm` approval probed on 2026-12-14), and pi 1.8.0 on 2026-12-08 (bash read-only hook spot-check on 2026-12-09; upgraded to pi 1.9.0 and approval-path probed on 2026-12-10). Kimi 0.38.0 has not been measured.

| | Claude Code 2.1.319 | Codex 0.166.0 | Devin 3000.12.32 | OpenCode 2.2.5 | cursor-agent 2026.11.05 | cmd 1.88.5 | cline 3.0.74 | agy 1.5.16 | omp 19.4.7 | pi 1.9.0 |
|---|---|---|---|---|---|---|---|---|---|---|
| Model | `--model` | `-m` | `--model` | No flag on the interactive command. `OPENCODE_CONFIG_CONTENT={"model":"provider/model"}` with `--standalone` | `--model` | `-m`, session-scoped — the global `model`/`provider` config keys were untouched in the before/after snapshot | `-m` beside `-P cline-pass` — the provider is taken from a `cline-pass/<model>` id, and any other model is a plan refusal (`model not supported`), because no config channel carries a provider | `--model` | `--model` | `--model` (`<provider>/<id>`, validated before launch) |
| Thinking depth | `--effort` (low, medium, high, xhigh, max) | `-c model_reasoning_effort=<level>` — low, medium, high, xhigh, max, ultra (the union across the model list; a per-model refusal is codex's own) | Part of the model ID | Not applied. `#variant` exists only on `opencode run` and has not been measured | Part of the model ID (`composer-2.5`, `gpt-5.3-codex-low`) | Not carried — `--effort` is accepted but writes the GLOBAL `reasoningEffort.<model>` config key (measured), so the adapter emits nothing and a cast effort is refused | `--thinking none`, `low`, `medium`, `high` or `xhigh`; there is no `max` | `--effort` (low, medium, high, xhigh, max) | `--thinking none, low, medium, high, xhigh, max` (`none` maps to `off`) | `--thinking none, low, medium, high, xhigh, max` (`none` maps to `off`) |
| First prompt, interactive | Positional | Positional | `--prompt-file` | `--prompt` | Positional; submits on open, fresh and resumed | Positional on a fresh launch only; a resume ignores it — send the prompt after the composer opens (the devin rule) | Positional on a fresh launch only; a resume ignores it — send the prompt after the composer opens (the devin rule) | `-i "<prompt>"` on a fresh launch only; a resume ignores it — send the prompt after the composer opens (the devin rule) | Positional, fresh and resumed (leading `@` / `-` prefixed with a space) | Positional, fresh and resumed (leading `@` / `-` prefixed with a space) |
| Resume by ID | `-r <id>`, prompt positional, context kept. On 2.1.321, after the hc core was stopped and started again, the same ID resumed and its transcript file kept growing | `codex resume <id> [prompt]`, same flags, context kept | `-r <id>`; ignores `--prompt-file`, so send the prompt after it opens | `-s <id>`; history shown and a new prompt accepted. Whether context is kept is not verified, because no model answered | `--resume <id>`, prompt positional, context kept (a code word was recalled) | `-r <id>` or `-r <name>` — a `-n <name>` at launch makes a resumable name; `--session <prefix>` and `-c` also work; context kept (a code word was recalled) | `--id <id>`, context kept (a recall question was answered correctly); the positional prompt is ignored | `--conversation <id>`; `-i` is not passed on a resume, so the prompt goes in after the composer opens; `--settings` `trustedWorkspaces` keeps the folder-trust dialog away when `[stage] answer_trust` is on, and shows it first when `answer_trust = false` on an untrusted cwd | `--resume <id>`, context kept (a code word was recalled); the positional prompt is submitted on resume too | `--session <id>`, context kept (`COBALT-417` recalled); positional prompt submitted on resume too (measured on 2026-12-08) |
| Choose the ID at launch | `--session-id <uuid>` | No. First line of `~/.codex/sessions/**/rollout-*.jsonl` | No. `devin list --format json` in the working directory | `-s ses_<anything>` creates it. The ID must start with `ses` | `create-chat` prints a uuid and `--resume <uuid>` starts in it; the stage instead finds the newest chat under `<config>/chats/<md5(cwd)>/<uuid>/` after launch — its `meta.json` holds the cwd | No — cmd mints the uuid. The stage finds the newest `<uuid>.jsonl` under `~/.commandcode/projects/<slug(cwd)>/` created at or after launch; line 1 `{"type":"session",...,"id","cwd"}` is authoritative | No — cline mints it. The stage finds the manifest `<id>/<id>.json` in the user's session store, created at or after launch, whose `cwd` is the role's and whose `pid` is the engine child of the terminal's `node` wrapper | No — agy mints it. `cache/last_conversations.json` maps the cwd to its id; else the newest `conversations/<uuid>.db` whose bytes carry the workspace URI | `--session-id <uuid>` at launch (`--resume <id>` on resume); stage reads id from argv (with legacy file-scan fallback) | `--session-id <uuid>` at launch (`--session <id>` on resume); stage reads id from argv |
| Permissions | `--permission-mode` | `-s`, `-a` | `--permission-mode`, `--respect-workspace-trust` | `--auto` approves all that is not denied; not used | `permissions.allow` `Shell(...)` rules, written per session into the role's own `cli-config.json` (see below) | `permissions.allow`/`deny` `Shell(...)` rules, written per launch into the workdir's `.commandcode/settings.json` (see below); `deny` carries `mcp__<server>` per global server | a stage-written work-area hook, `<cwd>/.cline/hooks/PreToolUse.sh`: the role's command rules, default-deny, the network tools and MCP names always cancelled (see below) | `--settings <dir>/.agy-settings.<role>.json` with `toolPermission: always-proceed` (session-only; other valid values on 1.5.16: `request-review`, `strict`, `proceed-in-sandbox`); `permissions.allow`/`deny` use `command(<prefix>)` without `*` | `--tools <guarded set> --no-extensions -e <role_dir>/omp-guard.js` + `omp-config.yml` (`approvalMode: yolo`, explicit denies for disabled/readonly tools): fail-closed ESM extension gating `tool_call`/`user_bash` and filtering `grep`/`glob` `tool_result` trees via `roles/<role>/omp-hook.sh` and 3-verdict `backlot hook omp` (`allow` / `ask` / `deny`, opening `ctx.ui.confirm` on `ask`) | `--no-extensions -e <role_dir>/pi-guard.js --no-mcp`: fail-closed ESM extension gating `tool_call`/`user_bash` and filtering `tool_result` via `roles/<role>/pi-hook.sh` and 3-verdict `backlot hook pi` (`allow` / `ask` / `deny`, opening `ctx.ui.confirm` on `ask`) |
| Folder trust | Dialog on first use inside a git repository — not seen in a plain folder — cursor on "No, exit": Down, then Enter, and the answer is saved in the user's Claude config. Keys sent as the dialog first paints are lost or can end the runner, so the stage waits 2 s and paces its keys | Dialog unless `-c 'projects={"<cwd>"={trust_level="trusted"}}'` is passed, which saves nothing | `--respect-workspace-trust false` | None seen | `--trust` skips the `⚠ Workspace Trust Required` dialog; the marker lands in the role's own `CURSOR_DATA_DIR/projects/<slug>/.workspace-trusted` | `--trust` skips `Do you trust the files in this folder?` (it only creates `projects/<slug>/`); an empty cwd auto-trusts. If seen, the stage never answers — it raises instead | None seen — a role's work area sits inside an existing repository | launch handles: `--settings` `trustedWorkspaces` = the work area (exact path; the global settings are untouched; measured on 1.5.18 on 2026-11-27) | None seen | None — `pi-agent/settings.json` sets `"defaultProjectTrust":"never"` |
| hc status (OSC 7501) | `done` seen | `idle` seen | Not measured | `idle` seen | None — no `]7501;` bytes in a full-session typescript, `status: null` throughout | None — no `]7501;` bytes in a typescript capture; hc's screen source still classifies idle/working/blocked(permission) fine | None — `hc get` showed `agent: null`; the stage's screen markers carry the role (S14a) | Native OSC 7501 (`app: "antigravity"`): `idle` on composer, `working` during turns and backgrounded tasks, `done` (with `msg`) after a turn, `blocked` with `kind: "permission"` or `"question"` (`waiting_for_person: false`) | Native OSC 7501 (`app: "omp"`) via `terminal.programStatus: true`: `idle`, `working`, `blocked` (`kind: "permission"`, `msg: "backlot permission …"`), `done`, `clear` measured live on `19.4.7` (`2026-12-14`); `omp-guard.js` emits `error` on `agent_end` after 5 consecutive identical tool failures | Native OSC 7501 (`app: "pi"`) via `PI_PROGRAM_STATUS=1`: `idle`, `working`, `done` (`status.kind: null`), `reported: true`, and `waiting_for_person: false` measured on `1.8.0` (`2026-12-08/09`), and nested `status` `blocked` (`kind: "permission"`, `msg: "backlot permission: …"`) measured on `1.9.0` (`2026-12-10`; top-level `waiting_for_person` and `reported` not sampled); `error` maps to `rate limited` on rate-limit text or bounded HTTP `429`, and `pi-guard.js` emits `error` after 5 consecutive identical tool failures |

omp keeps its SQLite stores under `PI_CODING_AGENT_DIR`; the adapter gives every hub and machine role
its own `roles/<role>/omp-agent` and symlinks the user's `~/.omp/agent/models.yml` when present. Two
live TUI sessions on one `agent.db` fail with `SQLiteError: database is locked` (measured on 19.4.1),
so per-role isolation lets several omp roles run concurrently on one host. `omp-config.yml` enables
native OSC 7501 (`terminal.programStatus: true`) and native token-threshold compaction
(`compaction.thresholdTokens`), disables unattended background overhead (`skills`, `lsp`, `mcp`,
`composer.predictions`, `recap`, `ttsr`, `providers.cacheWarming`, auto-update, autoQA, telemetry),
and pairs with `--tools` + `--no-extensions -e <role_dir>/omp-guard.js` + `omp-hook.sh` for fail-closed
worktree confinement, `backlot permit` / `ctx.ui.confirm` approvals, and `omp-signals.jsonl` metrics.

pi keeps each role isolated under `roles/<role>/pi-agent` (`--agent-dir`) and `roles/<role>/pi-sessions`
(`--session-dir`), symlinks required `~/.pi/agent/models.json` and optional `~/.pi/agent/auth.json` (never
falling back to the stage process `HOME` on hub roles), writes `settings.json` (`defaultProjectTrust: "never"`),
and gates tools and user bash through `--no-extensions -e <role_dir>/pi-guard.js --no-mcp` and `pi-hook.sh`.

## Capabilities

One row per runner, generated from `RunnerCaps` in `backlot-model` — the stage reads the same facts,
and the docs test fails when this drifts.

<!-- BEGIN GENERATED runner-caps -->
| Runner | Effort | Model | First prompt | Resume | Session discovery | Folder trust | Prompt detection | Allow | Deny | Status source | Compaction | Hooks |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Claude Code | required (low, medium, high, xhigh, max) | `--model` | positional | --session-id, -r (keeps prompt) | argv | stage answers | screen block, hook, structured status | `enter` | `esc` | fork inference | env `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` | UserPromptSubmit, PreToolUse, PostToolUse, PostToolUseFailure, PermissionRequest, Notification, Stop, StopFailure |
| Codex | required (low, medium, high, xhigh, max, ultra) | `-m` | positional | `resume <id>` (keeps prompt) | files | launch handles | screen block, structured status | `enter` | `esc` | fork inference | `-c model_auto_compact_token_limit=<tokens>` | SessionStart, PreToolUse, PostToolUse, Stop |
| Devin | optional (ignored) | `--model` | `--prompt-file` (file) | `-r` (prompt after open; id not read from argv) | `devin list --format json` | launch handles | screen block, hook, structured status | `enter` | `esc` | native 7501 | no compaction control | SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PermissionRequest, Stop, SessionEnd |
| OpenCode | optional (ignored) | `OPENCODE_CONFIG_CONTENT` | `--prompt` | -s (keeps prompt) | argv | not applicable | structured status | none sent | none sent | fork inference | no compaction control | SessionStart, PreToolUse, PostToolUse, Stop |
| cursor-agent | none | `--model` | positional | `--resume` (keeps prompt; id not read from argv) | files | launch handles | screen block, structured status | `y` | none sent | fork inference | no compaction control | SessionStart, PreToolUse, PostToolUse, Stop |
| cmd | none | `-m` | positional | -r, --resume, --session (prompt after open) | files | launch handles | screen block, structured status | `enter` | `esc` | fork inference | no compaction control | SessionStart, PreToolUse, PostToolUse, Stop |
| cline | required (none, low, medium, high, xhigh) | `-P cline-pass -m` | positional | --id (prompt after open) | files | not applicable | screen block | none sent | none sent | screen only | no compaction control | PreToolUse |
| omp | required (none, low, medium, high, xhigh, max) | `--model` | positional | --resume, --session-id (keeps prompt) | argv | not applicable | screen block, structured status | `enter` | `esc` | native 7501 | `omp-config.yml` | tool_call, tool_result, user_bash |
| pi | required (none, low, medium, high, xhigh, max) | `--model` | positional | --session, --session-id (keeps prompt) | argv | not applicable | screen block, structured status | `enter` | `esc` | native 7501 | `settings.json` | tool_call, tool_result, user_bash |
| agy | required (low, medium, high, xhigh, max) | `--model` | `-i` | --conversation (prompt after open) | cwd map, then sqlite | launch handles | screen block, structured status | none sent | none sent | native 7501 | env `AGY_CLI_AUTO_COMPACT_OVERRIDE` | SessionStart, PreInvocation, PreToolUse, PostToolUse, PostInvocation, Stop |
| fake | required (low, medium, high) | `FAKE_MODEL` | not carried | none | terminal name | stage answers | screen block, hook | `enter` | `esc` | screen only | no compaction control | UserPromptSubmit, PreToolUse, PostToolUse, PostToolUseFailure, PermissionRequest, Notification, Stop, StopFailure |
<!-- END GENERATED runner-caps -->

## Pre-tool hook allow decisions

These rows are **from docs/code, not probed live**. The 2026-11-28 review deliberately did not run a
logged-in runner or copy any credential into a scratch home. "Skips prompt" therefore means the
runner's documented hook protocol has an explicit allow decision which its permission flow honours;
where the protocol or wiring is uncertain, backlot relies on the step-1 auto-answer instead. (Exception: the `pi` row below includes live 2026-12-08, 2026-12-09, and 2026-12-10 probe results.)

| Runner | Hook event wired by backlot | Exact allow output | Skips prompt? |
|---|---|---|---|
| Claude Code | `PreToolUse` in the session `--settings` file | `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","permissionDecisionReason":"provably read-only command"}}` | Yes — Claude Code's public hook reference says `allow` skips the interactive permission prompt, while managed deny/ask rules still apply |
| Command Code | `PreToolUse` in `.commandcode/settings.json` | Same nested `hookSpecificOutput` JSON as Claude Code | Unclear — the public schema accepts `"allow"`, but the bundled implementation's visible decision logic handles `"deny"`; the auto-answer is the relied-on path |
| Devin | `PermissionRequest` in `.devin/config.local.json` | `{"decision":"approve","reason":"provably read-only command"}` | Yes — Devin's public hook reference uses top-level `decision: "approve"` for a permission request |
| cursor-agent | `beforeShellExecution` in the workdir's `.cursor/hooks.json` | `{"permission":"allow","user_message":"provably read-only command"}` | Yes in the bundled hook implementation; auto-answer remains the fallback where project hooks are unavailable |
| agy | `PreToolUse` in `.agents/hooks.json` | `{"decision":"allow"}` | Yes — measured hook protocol: empty stdout or this decision allows, while `deny` blocks. agy roles already run with `toolPermission: always-proceed`, so the important fail-safe is that backlot never emits `deny` for a read-only command |
| pi | `tool_call` in `roles/<role>/pi-guard.js` → `roles/<role>/pi-hook.sh` → `backlot hook pi` (for unruled `bash` segments) | `{"decision":"allow","cancel":false}` (`backlot hook pi` also returns `{"decision":"ask","cancel":true,"reason":…}` to open `ctx.ui.confirm` or `{"decision":"deny","cancel":true,"errorMessage":…}` on hard-denies; `allow` appends `PermitAutoAllow` to `pi-signals.jsonl` in role mode, currently logging `reason: "provably read-only command"` across read-only, remote-only, `[[checks]]`, and remembered-permit pre-allows) | Yes — `pi-guard.js` decides synchronously before execution: `allow` runs without a dialog (provably read-only, remote-only, exact single-line `[[checks]]`, and remembered `PermitKind::Shell` grants), `deny` blocks outright (`env`, secrets), and `ask` opens `pi`'s `ctx.ui.confirm` dialog (`backlot permission: …`); probed live on `pi 1.9.0` / `node v24.19.0` on 2026-12-10 across 6 scenarios (and on `1.8.0` on 2026-12-08/09) |
| omp | `tool_call` in `roles/<role>/omp-guard.js` → `roles/<role>/omp-hook.sh` → `backlot hook omp` (for unruled `bash` segments) | Same 3-verdict JSON as `pi` (`allow` / `ask` / `deny`), logging `PermitAutoAllow` to `omp-signals.jsonl` | Yes — `omp-guard.js` validates `bash` (including `input.cwd`), `read`, `edit`, `write`, `glob`, `grep`, and `todo` before execution, filters `grep`/`glob` markdown-grouped `tool_result` trees fail-closed, and opens `omp`'s `ctx.ui.confirm` rounded box on `ask` (emitting OSC 7501 `state=blocked:kind=permission:app=omp`); probed live on `omp 19.4.7` on 2026-12-14 |

Declared cargo checks can also pin one Rust toolchain context. When every cargo `fmt`/`test`/`clippy`
check that mentions `RUSTUP_TOOLCHAIN` and `CARGO_TARGET_DIR` agrees on the same values and cargo path,
actor launches receive those two variables (with `$HOME` expanded) and the conventional `$HOME/.cargo/bin`
directory on `PATH` after the role shim. Fixed roles receive neither the overlay nor any new cargo
permission rule. Plain `cargo …` therefore keeps the shim and the runner's existing benign-cargo rule.
The same derived context also recognizes the exact env-prefixed absolute-cargo form for `fmt`, `test`
and `clippy` inside the actor work area; extra env assignments, wrappers, chained commands, other cargo
verbs and non-cargo commands do not match.

For hub actors, Claude Code, Command Code, Devin, cursor-agent and agy share the hook classifier that
auto-allows only those exact pinned shapes, or plain pinned cargo under the exact prepared environment.
Command Code additionally receives exact native `Shell(<pinned prefix>:*)` rules and plain
`cargo fmt|test|clippy` verb prefixes because its hook-allow path is uncertain. Because cmd's native
prefix rules cannot express a missing argument or a cwd, the cmd pre-tool hook refuses a recognized
plain or pinned cargo shape outside the actor work area, with a path/config selector such as
`--manifest-path` or `--target-dir`, or (for plain cargo) without the pinned launch environment. That
hard refusal is the enforcement complement of cmd's cwd-blind native prefixes, not a user approval.
It applies only to hub actor roles in a studio with one consistent pin: an unpinned studio, a fixed
role, a readonly actor or a machine role gets no cargo decision from this hook and keeps its previous
prompt/allow behavior. Claude's hook command passes `--runner claude`, so Claude shares both the
auto-allow classifier and the same hard-refusal enforcement for recognized cargo shapes. Machine
actors receive the same launch
environment using the machine's own probed `HOME`, but exact-command hook auto-allow and refusal stay
hub-only because a machine role has no local ledger. Codex and OpenCode have no proven permission-hook
allow path in the table above; cline already runs its measured local-approval mode rather than
interactive permission prompts.

### Hook working-directory provenance

Every wired pre-tool decision (`agy`, `claude`, `cmd`, `cline`, `pi`, and the shared read-only
classifier) resolves the working directory of the tool call from the hook payload before it applies
any cwd-sensitive allow or scope rule:

1. A tool-call-scoped cwd (`tool_input.cwd` on `claude`/`cmd`, `toolCall.args.Cwd` on `agy`,
   `tool_call.input.cwd` on `pi`) wins over the payload's session cwd
   (`cwd`/`workingDirectory`/`workdir`).
2. A relative tool-call cwd resolves against an absolute session cwd. A relative directory with no
   absolute session cwd is not proven.
3. A payload that carries no cwd is only proven when the hook subprocess was launched from the
   project's `<workspace>/.agents` directory that contains `hooks.json`: that directory strips back
   to its parent `<workspace>`.
4. Anything else is unproven, and the hook fails closed for cwd-sensitive allow and scope rules.
   `cmd`/`claude` answer `deny` in their `hookSpecificOutput`, `agy` answers
   `{"decision":"deny","reason":…}`, `cline` answers `{"cancel":true,…}`, and `pi` answers its
   `deny` JSON. None of them fall back to the hook subprocess's ambient
   `std::env::current_dir()`, and a recognized pinned-cargo shape with an unproven cwd is refused
   for the same reason. The shared read-only classifier returns no allow when the cwd is unproven.

Screen detection exists only on the followcat core and covers each agent partially (`docs/screen-status.md` in that core).
On official hc, an agent that does not report status has none, so the stage's own screen sampling matters there. Running
backlot on official hc is intended but has not been verified.

## Work states

The stage's watch pass reads each live role's visible screen (`terminal.read`, `lines: 0`, at most
once a second per role) and classifies it `working`, `waiting` or `blocked` for the summary. A
prompt is checked before the working marker — a prompt can sit on a screen that still shows the
working line — and anything unmatched is `waiting`, the role answering to nothing. The ledger never
sees it.

| Runner | `blocked` | `working` | Markers from |
|---|---|---|---|
| Claude Code | a line containing `Do you want to` and a line trimmed to `❯ 1.`; or the folder-trust dialog | `esc to interrupt`, or a spinner line: a trimmed line of one glyph from `·✢✳✶✻✽*`, a space, a word ending in `…` | Measured on 2.1.319 — trust dialog, permission prompt, spinner line |
| Codex | a line containing `Would you like to` and a line trimmed to `› 1.` | `esc to interrupt` | An older capture — not measured on 0.166.0 |
| Devin | an `Allow` picker line — an optional `❭` cursor, `← ◼◼◼◼ →` and any scope word after the arrows — plus a `Deny` option line, cursor optional on both | `to interrupt` | Live 3000.12.32 screens — `esc twice to interrupt`, the `❭ Allow ← ◼◼◼◼ → Once`/`Deny` prompt with the cursor on `Allow` |
| OpenCode | `Permission required` and `Allow once` | `esc interrupt` | Permission text from a capture; the working marker is not measured |
| cursor-agent | the workspace-trust dialog — `Workspace Trust Required` and `Trust this workspace` together; or any approval picker below the last full-width `─` divider — a `→ ` option-cursor line, a `Run Everything (shift+tab)` footer, and `allowlist`/`approval` wording or a tool question (`… this file?`, `… this command?`, `Proceed with this edit?`). The question's own words are not the marker, so a picker kind not yet named still blocks | `ctrl+c to stop`, or a spinner line — one or two braille glyphs, a space, then `Composing` or `Running … tokens`. A transcript line starting `Running the` is not one | Shell picker measured on 2026.11.05; the generic picker shape — `Write to this file?` and the rest — from the S12e run and the fork's `cursor.toml` |
| cmd | the folder-trust dialog — `Do you trust the files in this folder?` and `Yes, proceed` together; or a permission prompt — `needs to execute`, `needs to run` or `make this edit to` plus a line starting `❯ 1.` | `esc to interrupt` on the status line — the rotating `*ing…` verb and the `✻ Worked for`/`✻ Thought for`/`⎿ Tip:` post-turn lines are not a turn | Measured on 1.88.5 |
| cline | `Cline needs permission` and `Approve tool call?` together — it must not appear under `--yolo`, which forces auto-approve on, so a screen showing it means the user switched the mode off | a braille spinner line from `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏` and a word after it (`⠏ Thinking... (esc to cancel)`), or `(esc to cancel)` alone. The composer stays on screen while it works, so its presence is not a turn by itself; a `▶ Thinking:` transcript line is a finished thought | Measured on 3.0.74 — idle, working and approval captures (S14a) |
| agy | the folder-trust dialog (`Accessing workspace:` and `Do you trust the contents of this project?` with `> Yes, I trust this folder` and `↑/↓ Navigate · enter Confirm`); or the command approval picker (`Requesting permission for:` and `Run this command?` with `> 1. Yes, run command` and `↑/↓ Navigate · tab Amend`); or a plan-mode question (`Question 1/1:` with `> 1.` and `↑/↓ Navigate · enter Select · esc Skip`). `esc to cancel` stays at the bottom on pickers, so `blocked` beats `working`. A model/settings picker (a `Switch Model` menu over a list of models) holds deliveries — neither a `question` nor a `permission prompt`, it reads `blocked` so the stage never types into the menu; an empty input box after a turn reads idle | `esc to cancel` on the bottom row, a braille spinner line (`\u{2801}..\u{28ff}` + two spaces + verb, e.g. `Generating...`, `Reading file...`, `Running command... Ns`, `Editing files...`), or a running background-task row (`● [HH:MM:SS] <cmd> running` with `1 task(s) · /tasks`, where `? for shortcuts` replaces `esc to cancel`). `▸ Thought for Ns, N tokens` and `? for shortcuts` alone are not working | Measured on 1.5.16 — trust dialog, normal turn, backgrounded long commands, plan-mode question, `request-review` and `strict` command pickers |
| omp | the docked `Allow tool: <name>` box with its `❯ Approve` option and `Deny` line — a denied bash command never shows it (it is refused in the transcript), so a prompt that appears is a policy `prompt`, a restricted folder or a safety override and the stage leaves it to the user | a line starting `⎋ ` — `⎋ Working…` while the model streams, `⎋ Running <label>` during a tool; the idle composer starts `π >` | Measured on 19.4.1 on `host-a` — a streaming turn, an auto-allowed `sleep 8`, the `Allow tool: bash` prompt from the old schema, and a denied `whoami` (no prompt) |
| pi | Border-bounded `ctx.ui.confirm` panel: equal-width col-0 `─` borders enclosing `backlot permission: <cmd>`, `Run this shell command?`, `→ Yes` / `No`, and footer hint (`esc cancel`, `escape/ctrl+c cancel`, or `escape cancel`) — matched by `work_pi::find_panel` (with headless top-scrolled fallback above blank lines) and gated in `permission_pi::episode_ready` on `status` being `None` or `blocked`/`permission` | Live working bar `── <braille U+2800..=U+28FF> Working ───...` (braille spinner glyph matched by `runners::work` and stripped during stall normalisation in `runners::normalise`), paired with native `PI_PROGRAM_STATUS=1` OSC 7501 status | Measured on `1.8.0` (2026-12-08/09) and upgraded `1.9.0` (2026-12-10 live approval-path probe across 6 scenarios) |
| `fake` | the last `fake-work:` line is `blocked` | the last `fake-work:` line is `working` | The script itself |

## Signal matrix

The screen is the fallback, not the first read. Each sample combines three sources in order —
the role's own hook signal (Claude only, S9f), the terminal's **structured state**, then the
screen markers above. `blocked` from any source wins; a source that reports nothing is skipped,
so an upstream core without screen inference still works on markers alone.

| Runner | `waiting_for_person` | `status.state` | `status.kind` | `activity.revision` | How it is filled |
|---|---|---|---|---|---|
| Devin | yes | yes — its own words | yes | yes | **Native OSC 7501** — Devin reports itself |
| Claude Code | yes | yes — the core's words | yes | yes | **Fork screen inference** via `claude.toml` (the runner emits no 7501 of its own; a native `done` record may coexist) |
| Codex | yes | yes | yes | yes | Fork inference via `codex.toml` |
| OpenCode | yes | yes | yes | yes | Fork inference via `opencode.toml` |
| cmd | yes | yes | yes | yes | Fork inference via `command-code.toml` |
| cline | no | no | no | no | None — no hook signal and no structured state; the screen markers carry it (S14a: `agent: null`) |
| cursor-agent | yes | yes | yes | yes | Fork inference via `cursor.toml` — lands with the core-side Repo-A work (`feat/cursor-manifest` on followcat/herdr-core); before that, the screen markers carry cursor alone |
| agy | no (`false` even when `status.state` is `blocked`) | yes (`idle`, `working`, `done`, `blocked`) | yes (`permission`, `question`) | yes — turn-level only (stays frozen during streaming, tool calls and backgrounded tasks; bumps on turn completion) | **Native OSC 7501** (`app: "antigravity"`) measured on 1.5.16 (`waiting_for_person` stays `false`; `work.rs` and `permit.rs` read the screen, and `activity.revision` stalls are disabled) |
| omp | no | no | no | no | None — no hook signal and no structured state measured on 19.4.1; the screen markers carry it |
| pi | no (`false` at every sample on `1.8.0` on 2026-12-08 and 2026-12-09; not sampled on 2026-12-10) | yes (`idle`, `working`, `done`, `blocked`; `error` drives rate-limit / `agent error` handling) | yes (`permission` during `ctx.ui.confirm`; `null` on `idle`/`working`/`done`) | yes — turn-level only (stays frozen during `working`/streaming; bumps on turn completion, `PI.mid_turn_revision = false`) | **Native OSC 7501** (`app: "pi"`) via `PI_PROGRAM_STATUS=1`: `reported: true`, `waiting_for_person: false`, and `activity.revision` stalls disabled measured on `1.8.0` (2026-12-08/09); nested `status` `blocked`/`permission` measured on `1.9.0` (2026-12-10; top-level `reported` and `waiting_for_person` not sampled); `backlot hook pi` emits `allow`/`ask`/`deny`, and `permission_pi::episode_ready` gates screen fallback on `status` `None` or `blocked`/`permission` |
| `fake` | yes | no | no | no | The script's own hook signal through the same `--settings` pair Claude gets; the screen markers carry the rest (S9f) |

How the structured fields are consumed:

- `waiting_for_person` → `blocked`, first. It catches prompt kinds no marker knows (cursor's
  file-write picker was the S12c gap). When the screen cannot identify the prompt's block, the
  episode raises `needs the user` and no approval key is ever bound to it.
- `status.state` → the work map (`working`, `blocked`, `idle`/`done`/`waiting` → waiting) with
  `status.msg` attached to the summary's doing line. `error` is the rate-limit taxonomy's input:
  it, or a **non-working** reporting core's screen naming a limit, raises `rate limited`, and
  the stage waits the parsed reset out and sends `continue` — three auto-retries, then the
  episode escalates. A weekly or monthly limit escalates at once. A non-working screen (or an
  `error` message) naming `Connection error` raises its own episode and gets the same bounded
  `continue`, on a 15-second wait; a rate limit on the same sample wins.
- `activity.revision` → feeds D4's unified liveness evidence track for runners whose revision advances
  mid-turn (`claude`, `codex`, `devin`, `opencode`, `cursor`, `cmd`): a change while `working`
  counts as activity and clears `stalled` with `activity resumed`. Runners whose revision is
  turn-level only (`agy`, `pi`) or absent (`cline`, `fake`) never count revision freezes against them.
  Across all runners, `runners/normalise.rs` strips animated braille spinners (`U+2800..=U+28FF`),
  Claude/cmd spinner glyphs, elapsed durations, `Thought for Ns, N tokens` headers, token
  counters, and status-line clocks before comparing screens for stalls so spinner-only redraws
  still stall (`screen animates only (spinner)`), while the delivery gate continues to inspect the
  raw screen.
- On an **upstream hc core** (no screen inference, no fork manifests), cmd and cursor report
  nothing at all — every structured field stays empty and the screen markers carry them, which
  is what the stage did before this upgrade.

## Prompt blocks

Before a recorded approval's key goes out, the screen on show is compared with the screen the
attention saved — through a *prompt block*, the whitespace-normalised region that names the prompt.
A mismatch sends nothing; so does a screen with no block on either side, for a runner the stage can
answer. Lines that move while the prompt waits are dropped first.

| Runner | Block | Status |
|---|---|---|
| Claude Code | From the last full-width `─` rule above `Do you want to proceed?` to the end of the screen — the ` Bash command` header, the description, the command between `╌` rules and the picker; spinner lines dropped | Built from the measured 2.1.319 layout; the comparison itself ran on `fake` only |
| `fake` | From the last `fake-work: blocked` line to the end — a `prompt:<text>` input echoes `fake-prompt: <text>` under it so two prompts differ | The script itself |
| Codex | From the last `Would you like to` line to the end | Unmeasured — best effort from its `blocked` markers |
| Devin | From the last `●` line above `Approval required` to the end — the command block, the judge's sentence and the picker with its `❭` cursor and scope word | Built from a live 3000.12.32 prompt read; Devin has not yet run as a studio role — only Claude has |
| OpenCode | none | No approval key is ever sent, so no block is mapped |
| cursor-agent | From the last `─` rule above the picker's `→ ` option-cursor line to the end — the `$ <command>` or the diff preview, the question, the ` in <path>`/`Add <Verb>(<path>)` target and the options. A diff preview's own `─` rule can open the block; the `Approval N of M` header stays out of it | Shell picker measured on 2026.11.05; file pickers from the S12e run and the fork's `cursor.toml` |
| cmd | From the last full-width `─` rule above the `❯ 1.` picker (or the `Command Code needs to` / `needs to …` / `make this edit to` / `Do you want to` header when unruled) to the end — covers `Execute Shell Command`, `Tool Permission` (`⚠ Outside the workspace`), and `Create File` dialogs | Measured on 1.88.5 / 1.93 |
| cline | From the last full-width `─` rule above `Cline needs permission` to the end — the tool name, the `$ <command>` preview and the `[y] Approve   [n] Deny` line | Measured on 3.0.74 (S14a). No key is ever sent for it, so the block is compared for the record only: a prompt under `--yolo` is the user's |
| agy | Command picker: from `Command` and the full-width `─` rule above `Requesting permission for:` to the end (`Run this command?`, numbered options, `↑/↓ Navigate` footer; `esc to cancel` stays at the bottom). Plan question: from `Question` and the full-width `─` rule above `Question N/M:` to the end (`↑/↓ Navigate · enter Select · esc Skip`) | Measured on 1.5.16 (approval keys stay `none sent`, escalated) |
| omp | none | No approval key is ever sent; the `--config` overlay decides bash before a prompt exists, so a prompt under `Allow tool:` is the user's |
| pi | Between the col-0 equal-width `─` opening and closing borders enclosing `backlot permission: <cmd>`, `Run this shell command?`, `→ Yes` / `No`, and cancel hint (`work_pi::find_panel`; falls back to `backlot permission:` when the top border scrolled off above blank lines). Moving the cursor between `→ Yes` and `No` changes the hashed block (`Fresh::Changed`) so `enter` is never sent after a cursor shift | Probed live on `pi 1.9.0` / `node v24.19.0` on 2026-12-10 (plus unit fixtures including the `escape/ctrl+c cancel` hint fixed in `t47`) |
| Anything else | none | — |

## Approval keys

A recorded `role.approval` sends one key while the saved prompt block is still the one on show —
`allow` takes the highlighted allow option, `deny` dismisses it.

<!-- BEGIN GENERATED approval-keys -->
| Runner | `allow` | `deny` | Markers from |
|---|---|---|---|
| Claude Code | `enter` | `esc` | Both measured on 2.1.319 — `enter` takes the allow option; `esc` does not run the command and waits for input |
| Codex | `enter` | `esc` | From its `› 1.` picker — still to be measured |
| Devin | `enter` | `esc` | Observed on 3000.12.32 — `enter` takes the highlighted `Once`, `esc` cancels |
| OpenCode | none sent | none sent | Not measured — the attention stays open for the user |
| cursor-agent | `y` | none sent | `y` takes the highlighted allow option — shell measured on 2026.11.05, the file picker's `(y)` from the S12e capture. A denied command is retried, so no deny key is mapped and the attention stays open |
| cmd | `enter` | `esc` | Both measured on 1.88.5 — `enter` takes `❯ 1. Yes` (run-once); `esc` or `3` ends the turn. Option `2` is never sent — it writes a project allow rule |
| cline | none sent | none sent | The block only appears when `--yolo`'s auto-approve was switched off by hand; both keys are a mode the stage must not change (S14a) |
| omp | `enter` | `esc` | `omp-guard.js` opens a `ctx.ui.confirm` rounded box (`backlot permission:`): `enter` confirms `❯ Yes`; `esc` cancels |
| pi | `enter` | `esc` | `pi-guard.js` opens a `ctx.ui.confirm` selector (`backlot permission:`): `enter` confirms `→ Yes`; `esc` cancels |
| agy | none sent | none sent | Unmeasured — the attention stays open for the user |
| fake | `enter` | `esc` | The script itself — byte-verified in `real_stage_closed_loop` |
<!-- END GENERATED approval-keys -->

### What a cursor file picker reaches for (S12f)

A `Write to this file?`-family picker names its target twice — the ` in <path>` line under the
question and the `Add <Verb>(<path>) to allowlist?` option — and the stage reads both (`Add` first).
An actor's `y` is the director's only while the displayed path is absolute and resolves — the deepest
existing ancestor canonicalised, so `..` and symlinks are real — strictly inside the role's own work
area, naming no `.git`, `.commandcode`, `.cursor` or `cursor` component. Anything else flags
`needs_user`: a target outside or escaping the area, a `~` or relative or empty path, a `…`-truncated
one, no path at all, and a picker whose question names nothing measured (`Run this mcp?`, a web
prompt). The shell picker is not path-checked — its command is read by the usual env-flag scan.

## Rules for adapters

- **Per-session flags only.** Interactive model switchers such as `/model` can change the account default. An adapter
  never sends one.
- **Environment profiles.** An actor may need its own proxy or other settings. Profiles are named in the user's config and
  passed through `terminal.run`'s `env`. Values are never written to labels, the ledger, the summary document or logs.
- **Launch one at a time.** Starting several agents at once has failed for some CLIs.
- **Rate limits are per account.** Some runners share one limit across all sessions, so casting needs account-level limits
  (`max_concurrent` per runner account).

## Pre-allowed tools (Claude Code)

Every Claude Code launch — fresh or resumed — carries one `--allowedTools` pair before `--model`: one
comma-separated value, so another `--flag` must follow it or the positional prompt is swallowed as a
tool name. The base pair is `Bash(backlot *)` and `Read(//<studio state dir>/**)` — the minimum a role
needs: its first step is a `backlot` command or reading its prompt or a message file, and those live
in the studio's state directory, outside its work folder — without the rules every one prompts and the
producer's and director's prompts reach the user.

Per role, on top of the base pair, and only in the argv — nothing is written to any settings file:

- **Every role** gets the native-safe shared read-only set — `git status`, `git log`, `git show`, `git diff`,
  `git branch --list`, `git branch --show-current`, `ls`, `wc`, `head`, `backlot msg show`, `backlot check-run`, each bare
  (`Bash(git log)`) and with arguments (`Bash(git log *)`). These are the forensics a role needs to
  understand a repo, a delivery or its own state, so a `git log` never asks a person (field notes
  1126 §5). `git branch` is never a bare rule — only its two listing forms, which git refuses to
  combine with a delete (measured: `git branch --list -D x` is a usage error).
- An **actor** adds the two writes its loop drives — `git add` and `git commit`, bare and starred —
  plus every declared check's `run` verbatim as `Bash(<run>)`.
- The **director** adds `git merge` and the declared checks.
- The **producer** and **writer** keep the base pair plus the read-only set; anything else still
  prompts and D9 answers it.

Nothing broader is pre-allowed: no `Bash(*)`, no bypass flag or mode, no `--add-dir`, no
`Edit`/`Write`, and the permission mode is unchanged. A `run` the rule syntax cannot hold — a
parenthesis or a comma — is never pre-allowed, though `studio new` accepts the cast; a `run`
reaching for `BACKLOT_*`, `env -i` or `--ignore-environment` is refused there outright. Whether
Claude Code actually matches these rules — and whether a wrapped `X=y git commit …` slips past them —
is not yet verified; `limits.md` keeps it for the S9f real-session run.

**A prefix rule sees the command, not its flags — this is a seatbelt, not a sandbox.** Every runner
here matches an allow rule on the leading words of one plain command, so a rule that names a
read-only command also permits that command's later *write-capable* flags: `git diff
--output=<file>`, `git log --output=<file>` and `git show --output=<file>` write to `<file>`
(measured: `git log --output=x` creates `x`). `rg` is different: its `--pre` flag executes an
arbitrary command, so the fixed `rg` coverage is never written as a native prefix; backlot answers
it only after its own whole-argv check. The native read-only set is sized to keep honest forensic
commands off the prompts, not to stop a hostile role — the ledger's role rules, the guard shims and
`git` hooks are the layers that refuse outward writes, and they too are a seatbelt over a
cooperative agent, not an OS sandbox. The honest limit is recorded here so nobody mistakes the
allow list for containment.

In the `Read` rule `//` is the rule syntax's absolute-path marker; a single leading `/` given on the
command line anchors at the primary working directory per the permissions documentation — it is not
an absolute path — so the studio dir's leading `/` is dropped and the `//` is written instead. The
base pair is measured on 2.1.319: the first real run's plain `backlot` calls and studio-dir reads ran
without prompting.

Two edges keep the `Bash` rule narrow. A role cannot change its identity: a `--as`, `--studio` or
`--task` flag that disagrees with the terminal's `BACKLOT_ROLE`, `BACKLOT_STUDIO` or `BACKLOT_TASK`
is refused before the command runs. And a chained, env-prefixed or wrapped command does not match
`Bash(backlot *)` — measured in the same run, every one prompted — so the role prompts demand one
plain command per shell call.

## Per-session files (cursor-agent)

cursor-agent has no allowed-tools flag, so the stage writes what each launch needs into the role's
own files instead — before every start and resume, and a failure there is attention, never a
half-configured role.

Every cursor role runs isolated: `CURSOR_CONFIG_DIR`, `CURSOR_DATA_DIR` and
`CURSOR_SANDBOX_POLICY_DIR` point under `roles/<role>/cursor/` in the studio state directory
(directories mode 700, stage-written files 600). The isolation is not total — the global
`~/.cursor/mcp.json` is still read from a hard-coded path (below), and a daily empty
`.agent-data-cleanup-<date>` marker still lands in the global `~/.cursor/projects/` — and one
network constant was measured: every run keeps a connection to `api3.cursor.sh:443` outside the
configured proxy, which `NODE_USE_ENV_PROXY=1` does not redirect, while the model and API traffic
go through the proxy. The login does not move — `auth.json` reads `XDG_CONFIG_HOME`, not
`CURSOR_CONFIG_DIR` — which is why a stage environment carrying a nonempty `XDG_CONFIG_HOME` is a
plan refusal rather than something the adapter overrides: `XDG_CONFIG_HOME` itself is never set.

The agent's own writes take the process umask — measured on the controlled run, where
`cli-config.json` landed group-readable and directories at 775 — so `roles/<role>/cursor/`
itself is the privacy boundary: every prepare forces it, `config/`, `data/` and `sandbox/` back
to 700, session discovery re-checks the root, and a dir found open raises one informational
`cursor dir was open` attention naming the path suffix. The bundle's own mkdir modes match:
only its sandbox-policies, agent-store and socket paths pin a mode; everything else inherits.
`CURSOR_SANDBOX_POLICY_DIR` relocation is unexercised, not broken — the bundle honors the
variable (`process.env.CURSOR_SANDBOX_POLICY_DIR?.trim()`, else `~/.cursor/sandbox-policies`),
but the run's director wrote no policy; the global policy churn seen then was the user's own
running Cursor IDE.

Two files are written on each launch. `config/cli-config.json` gets the role's `permissions.allow`
— `Shell(...)` rules in the narrowest form the bundle's matcher takes: a rule without `*` or `:`
matches only the command equal to it or starting with it plus a space, the command also tried as
its executable's basename — so `Shell(backlot)` covers `backlot status`, `Shell(git merge)`
reaches `git merge …` alone, and there is no starred variant. An existing file keeps every other
key byte-for-byte — `authInfo` above all — with only the `permissions` value spliced. The base
rule is `Shell(backlot)`; **every** role adds the native-safe shared read-only set — `git status`, `git log`,
`git show`, `git diff`, `git branch --list`, `git branch --show-current`, `ls`, `wc`, `head`,
`backlot msg show`, `backlot check-run` — an actor also `git add` and `git commit`, the director also `git merge`, and both every declared
check's `run` verbatim. Only `git branch`'s two listing forms are rules; the bare family stays out
because the matcher's prefix form would also allow `git branch -D`. Nothing broader is written — no `Shell(*)`, no
`--force`, `--yolo` or `--approve-mcps` — and a `run` holding `()` `,` `*?[]{}:` or `\` is not
expressible (`,` splits rules, `:` splits a command from its argument pattern, the rest are glob
or syntax characters), so it is simply never pre-allowed.

`data/projects/<slug>/mcp-disabled.json` holds the names of the user's global MCP servers —
`~/.cursor/mcp.json` is read from a hard-coded path regardless of `CURSOR_CONFIG_DIR` and holds
paid tools a role must never see; only the server names are read, never the values. Measured on
the controlled run: `cursor-agent mcp list` under the role's env listed the user's server as
`disabled`. The slug is cursor's own: non-alphanumeric runs collapse to one `-`, ends trimmed.
`--trust` at launch writes the workspace-trust marker into the same isolated `projects/<slug>/`,
so it stays per role.

cursor-agent assigns the chat id itself, so a session is found after launch: the newest uuid
directory under `config/chats/<md5(absolute cwd)>/` whose `meta.json` names the role's cwd and was
created at or after the launch. `--resume <id>` then restarts it with context — measured
resuming the same uuid with its full transcript after a kill. The `runner_version` the ledger
records on `role.started`/`role.resumed` comes from the launch program itself —
`cursor-agent --version`, never `cursor --version`, which is the IDE launcher — cached per
program. Effort lives in the model id (`gpt-5.3-codex-low`), so `--model` carries both, a cast
with `effort` is refused at `studio new`, and none is recorded. Never used: `--print`/`-p` (a
different run mode the stage cannot watch), `--output-format` (print mode only) and
`--workspace` (the terminal's cwd already picks the workspace).

## Per-session files (cmd)

cmd has no per-role config or auth isolation — `~/.commandcode` hangs off `HOME` and roles share
the user's account — so the boundary is the workdir's own `.commandcode/settings.json`, written
before every start and resume (cmd reads the project file once at launch), plus the project slug
directory under `~/.commandcode/projects/` that `--trust` creates.

The file carries `{"permissions":{"allow":..,"deny":..}}`; an existing file keeps every other
byte — only the `permissions` value is spliced (the same byte-exact splice as cursor's
`cli-config.json`). `allow` holds `Shell(...)` rules in the bundle's prefix form — the base
`Shell(backlot)` covers `backlot status`; **every** role adds the native-safe shared read-only set
(`Shell(git status:*)`, `git log`, `git show`, `git diff`, `git branch --list`,
`git branch --show-current`, `ls`, `wc`, `head`, `backlot msg show`, `backlot check-run`); an actor also `Shell(git add:*)` and
`git commit`, the director also `git merge`, and both every declared check's `run` verbatim as
`Shell(<run>:*)`. Only `git branch`'s two listing forms are rules — the bare prefix would also
allow `git branch -D`. Every `&&`/`||`/`;`/pipe subcommand
must match an allow rule and an env-assignment prefix breaks the match (measured), so a declared
check stays a single plain command — the same constraint the cursor rules document. A `run`
holding `()` `\` `*?[]{}` `:` or `,` is not expressible — the first groups are glob or syntax,
`:` is the rule's own command/argument split and `,` is filtered like cursor — so it is simply
never pre-allowed, though the cast accepted it.

`deny` carries `mcp__<server>` once per server the global `~/.commandcode/mcp.json` names — names
only are read, never the values — because a project `mcp.json` is additive and cannot disable a
user server (measured). Nothing broader is written — no `Shell(*)`, no `--yolo`,
`--dangerously-skip-permissions`, `--permission-mode`, `--tools-*`, `--config`, `-p`,
`--output-format`, `--no-session`, `-w` or `--cloud` — and `--effort` is never passed either: it
rewrites the global `reasoningEffort.<model>` key, so a `cmd` cast with `effort` is refused at
`studio new` and the adapter emits nothing.

The launch always passes `--add-dir <dir>` — the studio state directory for a role,
and `<base>/studios` for Hollywood, the sibling of its `<base>/hollywood` cwd. The flag
only feeds the model's `<workspace>` context: the tool permission check builds its runtime
without the add-dir list, so the flag alone does **not** stop the
`Outside the workspace — …` prompt (measured on 1.93). What stops it is
`permissions.additionalDirectories` in the same project settings file, written with the
same directory beside `allow` and `deny` (the stage owns those three keys and keeps every
other member). A role's cwd is its worktree and Hollywood's is `hollywood/`, so without
it a stage-sent message file (`<studio dir>/messages/<n>-….md`), prompt or requirement
read stayed at the prompt and the guarded send never delivered. Both the flag and the
key ride fresh and resumed launches alike.

cmd mints the session uuid itself, so a session is found after launch: the newest
`<uuid>.jsonl` under `~/.commandcode/projects/<slug(cwd)>/` created at or after the launch —
line 1 `{"type":"session","version":3,"id","cwd",...}` is authoritative; `.checkpoints.jsonl`
companions do not count. The slug is cmd's own: lowercase, camel boundaries split
(`AControl` → `a-control`), non-alphanumeric runs collapse to `-`, empty → `root`. A fresh
launch also passes `-n <terminal>` (`bl-<studio>-<role>`), so the session keeps a resumable name
alongside the recorded uuid. `-r <id>` resumes by either; the positional prompt is ignored on
resume, so the prompt goes in after the composer opens — the same rule the devin adapter follows.
`runner_version` comes from `cmd --version`. `NODE_USE_ENV_PROXY=1` always rides in the launch
env — measured: without it the model traffic bypasses the company proxy (two persistent direct
connections stay regardless). Quirks recorded, not handled: `--no-auto-update` does not stop the
background self-update; read-only commands (`git status|log|diff`) never prompt; a leading
`sleep N` is refused by cmd's own guard above the permission layer — a `Blocked:` line is a
refusal, not a permission prompt; and non-TTY invocation dies cleanly
(`Interactive mode requires a TTY`).

Hooks (measured on `cmd 1.93.0`): `cmd::prepare` splices `"hooks"` beside `"permissions"` in the
same `.commandcode/settings.json` (preserving `authInfo`, unrelated keys, and any non-backlot user
hooks), wiring `SessionStart`, `PreToolUse`, `PostToolUse`, and `Stop` (with `matcher` omitted and
`timeout: 5`) to `<backlot> hook --runner cmd --file <signals.jsonl>`. Payloads carry snake_case
`hook_event_name` and `session_id` matching the `<uuid>.jsonl` transcript file id; empty stdout +
exit 0 allows cleanly, and no `PermissionRequest`/`Notification` hook exists
(`prompt_detection.hook` stays `false`). New files are added to `<git>/info/exclude`; if
`.commandcode/settings.json` is already tracked in git, `prepare` leaves it untouched, logs
`hooks unavailable`, and raises an Info `hooks unavailable` attention.

## Per-work-area hooks (Devin)

Measured on Devin 3000.14.30821 (with `swe-2-flash-medium`). Devin supports per-work-area
configuration in `<cwd>/.devin/config.local.json` alongside `--permission-mode` and
`--respect-workspace-trust false` without touching `~/.config/devin/config.json`.

Before every start and resume, `devin::prepare` splices top-level `"hooks"` (preserving existing
keys and non-backlot hook entries byte-for-byte) wiring `SessionStart`, `UserPromptSubmit`,
`PreToolUse`, `PostToolUse`, `PermissionRequest`, `Stop`, and `SessionEnd` (`"matcher": ""`,
`"timeout": 5`) to `<backlot> hook --runner devin --file <signals.jsonl>`. Payloads carry
snake_case `hook_event_name` and `session_id` matching `devin list --format json`'s `id`, and empty
stdout + exit 0 lets prompts proceed. `PermissionRequest` includes `tool_name` (such as `exec`) and
`tool_input` (`command` or `file_path`), enabling `prompt_detection.hook = true`. New
`.devin/config.local.json` files are added to `<git>/info/exclude` (Devin excludes
`.devin/mcp_config.local.json` itself, not `config.local.json`); if already tracked in git,
`devin::prepare` skips writing it, logs `hooks unavailable`, and raises an Info `hooks unavailable`
attention.

Devin takes no argv allow list; `--permission-mode smart` stays the gate. A studio role's rules are
written instead into the same per-work-area `permissions.allow` (the member the file already
carries), in Devin's own rule syntax. First `Exec(backlot)`: every `backlot` command, as claude's
`Bash(backlot *)` and cursor's and cmd's `Shell(backlot)` — backlot itself refuses what the role may
not do. Without it Devin's judge stopped `backlot progress`, `guide` and `deliver` as outward sends,
and each stop went to the person. Then the shared read-only set, one `Exec(<cmd>)` per command — `Exec(git
status)`, `Exec(git log)`, `Exec(git show)`, `Exec(git diff)`, `Exec(git branch --list)`, `Exec(git
branch --show-current)`, `Exec(ls)`, `Exec(wc)`, `Exec(head)`, `Exec(backlot msg show)`, `Exec(backlot check-run)`. Devin's rules are prefix
matches (`Exec(ls)` permits `ls -a`, `Exec(grep)` permits `grep -n x`), so a single entry per
command is the whole rule — there is no ` *` form and no `Bash(...)`, unlike claude. The splice
replaces only `allow`; any other `permissions` member (`deny` and the rest) keeps its bytes, and
Hollywood, the overseer, gets none. Nothing a role's job adds (an actor's commits, the director's
merge, a check's `run`) is pre-allowed here. Tests pin only the file format; field prompts suggest
`smart` honours the member (see `limits.md`).

## Per-session files (cline)

Cline shares the user's login, settings and session store — no per-role config, data or auth tree, the
same reality cmd has. The role boundary is the work area: a hook the stage writes before launch, plus a
mask file for MCP. Both are rewritten at every start and resume.

- **`<cwd>/.cline/hooks/PreToolUse.sh`** (mode 0755) — the permission layer (S14a section 5). Cline runs
  it before every tool call with `.tool_call.name` and `.tool_call.input` as JSON on stdin; printing
  `{"cancel":true,"errorMessage":"…"}` refuses the call and ends the agent's turn, `{"cancel":false}`
  lets it run. The script is plain POSIX `sh` — no `jq`, because nothing else here assumes it — and
  default-deny:
  - the payload's strings are decoded before any check: JSON escapes are unescaped, `\n` and `\r`
    become a command separator, and `\b`, `\f` and `\uXXXX` refuse the whole call — so an escaped
    quote, a backtick between escaped quotes or an escaped newline cannot slip a second command past
    a prefix match;
  - allowed: `run_commands` whose every segment is one of the role's rules — `backlot` plus the
    native-safe shared read-only set (`git status`, `git log`, `git show`, `git diff`, `git branch --list`,
    `git branch --show-current`, `ls`, `wc`, `head`, `backlot msg show`, `backlot check-run`) for **every** role; an actor's `git add`
    and `git commit`; the director's `git merge`; each declared check verbatim. Only `git branch`'s
    two listing forms are rules, never the bare family. A command is split on `;`, `&&`, `||`, `|` and a
    decoded newline, and every part must match on its own; `$`, a backtick, a redirection, or `(` `)`
    `{` `}` in a segment refuses it, so nothing reaches past the prefix that matched;
  - allowed: `read_files` for any path but the secret ones (`.ssh`, `.aws`, `.gnupg`, `.netrc`,
    `.git-credentials`, `id_rsa*`, `.credentials*`, `.env*`, `.npmrc`, `.pypirc`, the gh and backlot
    configs, the stage's own files, any `/proc/<pid>/environ`, the agent CLIs' own stores — `.claude/`,
    `.codex/auth.json`, `.cursor/`, `.config/cursor/`, `.config/devin/`, `.commandcode/` — plus
    `.docker/config.json`, `.kube/config`, `.config/secrets/` and the shell start-up files `.zshrc`,
    `.bashrc`, `.profile`, `.zshenv`, `.bash_profile`) and any `..` path; `editor` only for a path
    strictly inside the role's work area, never `.git/` or `.cline/`;
  - `search_codebase`'s input shape is unmeasured, so every string in it that looks like a path —
    absolute, `~`-relative or holding a `/` — goes through the same `..` and secret checks as a read.
  - quoting is understood, not stripped: a rule is plain unquoted words, so `git commit -m
    "fix(runners): tidy"` is one allowed segment while `"curl" x`, an unterminated quote, a `$(…)` or a
    backtick inside double quotes refuse. Every word of an allowed segment is checked for a secret
    too — `git diff --no-index /proc/self/environ /dev/null` prints the environment and a commit's
    `-F` would echo it — with an `--opt=value`'s value checked as well.
  - the rules limit which programs start, not what code runs: an allowed `cargo test` runs the
    project's build scripts and tests, which the role itself may have written. Shell env mutations
    (`env`, `export`, `unset`, `declare`, `typeset` altering `BACKLOT_*`, `GIT_CONFIG_*`, or `PATH`)
    and self-approval/mutation calls (`backlot card`, `backlot perms`, `--as user`) are also cancelled
    in `PreToolUse.sh`.
  - always refused: `web_search`, `fetch_web_content`, `composio_*`, every `<server>__<tool>` MCP name,
    and every tool the list above does not name (`ask_question`, `skills`, an unknown name).
  A cancel ends the turn exactly as cmd's `esc` deny does: the agent does not retry, and it is told the
  action is outside the role and should be asked for through `backlot` — the actor's next step is a
  `backlot ask`/`tell`, which the rules let through.
- **`roles/<role>/cline-signals.jsonl`** — one line per decision in the shape `signals.rs` reads:
  `ts_ms`, `event: PreToolUse`, `decision: allow|cancel`, `tool_name` and one bounded target (the
  command or path, cut to 200 characters). Never file contents — an `editor` call's `new_text` and
  `old_text` are not recorded. The line carries no session id (the hook cannot know it), so the stage's
  session-filtered read ignores it today: the record is for a person, ready to bind to an attention once
  cline exposes its own id.
- **`roles/<role>/cline-mcp.json`** — `{"mcpServers":{}}`, the role's whole MCP policy while the studio
  has none for roles. `CLINE_MCP_SETTINGS_PATH` points cline at it, which removes every global server
  from a `--yolo` session (measured). The stage's env reaches the agent's commands only because of
  `--yolo`.
- **`/.cline/` in the worktree's `info/exclude`** — the hook directory never shows up in the actor's
  `git status`. The stage appends the line once, following a linked worktree's `gitdir:` pointer to the
  real git directory.

Why `--yolo`, and what it costs:

- `cline -i` runs its session in a per-user hub daemon by default, and tool commands are children of the
  hub: they get the **hub's environment**, so `BACKLOT_STUDIO`, `BACKLOT_ROLE`, `BACKLOT_TASK`,
  `BACKLOT_STATE_DIR` and `PATH` never reach the actor. `--yolo` is the one switch that selects the local
  backend, which is why every argv carries it. `--data-dir` would too, but it relocates the login
  (`settings/providers.json`) and the TUI then opens on a sign-in screen, so it is never passed.
- Without `--data-dir` the launch flags may rewrite the user's global providers file (per-provider
  `settings.model` and `settings.reasoning`). That is the cursor `--model` class of side effect:
  documented, not restored.
- `Tab` (plan/act) and `Shift+Tab` (auto-approve) persist to the user's global settings file; the stage
  never presses them.
- `--hooks-dir` has no effect in any mode and is never passed; a workspace hook is found by its path.
- The signals file's lines carry no session id, so the stage's session-filtered signal read does not use
  them for the work state today: the screen markers carry it, as they do for cmd.

Discovery and resume: the id is cline's own (`<epoch ms>_<5 lowercase chars>`). The stage looks for the
manifest the launch wrote, at or after the role's start, whose `cwd` (or `workspace_root`) is the role's
and whose `pid` is the engine process — the `.cline` child of the foreground `node` wrapper the terminal
reports. Directories with no manifest, a manifest for another folder and another process's session are
skipped. `--id <id>` resumes; the positional prompt is ignored on a resume, so the stage sends the
prompt after the idle composer shows (the devin and cmd rule).

## Per-session file (agy)

Measured on agy 1.5.16 (with session-discovery layout from 1.5.14–1.5.16; `trustedWorkspaces` measured on 1.5.18 on 2026-11-27).

- `agy --help` documents `--mode` (`accept-edits`, `auto`, `plan`), `--effort`
  (`low`, `medium`, `high`, `xhigh`, `max`), `--model`, `--settings` (a JSON object or file path,
  session-only and never saved), `-i`/`--prompt-interactive`, `--conversation <id>` to resume, and
  `-c`/`--continue` as a boolean continue-most-recent. `agy models` prints the model ids —
  Gemini families plus orchestrator, claude and gpt-oss rows, the thinking depth in each id.
- The reference launch is `agy --mode accept-edits --effort high --settings <dir>/.agy-settings.<role>.json
  -i "<prompt>"`. The adapter's argv is that shape with `--model` added; `standard`, `worktree`,
  and `readonly` all take `accept-edits`, while `readonly` adds mutating `command(git ...)` prefixes
  to `.agy-settings.<role>.json` `permissions.deny` and blocks file-write tools in `PreToolUse`.
- The session store is `~/.gemini/antigravity-cli/conversations/<uuid>.db` — one sqlite file per
  conversation whose bytes embed the workspace's `file://` URIs verbatim (percent-encoded when the
  path needs it). On agy 1.5.14+ the db does not always carry the workspace URI: agy keeps
  `~/.gemini/antigravity-cli/cache/last_conversations.json`, a JSON object mapping an absolute cwd
  to the id of the last conversation started there, so the stage first takes the id that file names
  for the role's exact cwd when `conversations/<id>.db` exists, is born at or after the role's start
  and no other role claims it. A missing, unreadable or malformed file — and an id that fails any of
  those checks — falls through to the byte scan below, which finds the newest `.db` at or after the
  role's start whose bytes carry the role cwd's URI — a plain scan, no sqlite dependency.
  `--conversation <id>` resumes; `-i` is not passed on a resume (the devin and cmd rule). When
  `[stage] answer_trust` is on (the default) or the cwd is already trusted, `--conversation <id>`
  restores the transcript straight to the idle composer with no dialog; with `answer_trust = false`
  in an untrusted folder it shows the folder-trust dialog first.
- The workdir's `.agy-settings.<role>.json` is the per-session boundary like cmd's project file:
  before every start and resume, `agy::prepare` writes (or splices byte-preservingly)
  `toolPermission: "always-proceed"` together with policy-aware `permissions.deny` containing the outward-action
  prefixes (`command(git push)` when policy is `none`, `command(gh pr)` unless `recorded` with `allow_gh_pr`,
  `command(gh release)`, `command(gh repo)`, `command(gh issue)`, `command(gh api)`, `command(hc update)`,
  `command(hc machine)`, `command(hc server stop)`, `command(hc run)`, `command(hc exec)`,
  `command(hc send)`, `command(hc keys)`, `command(hc connect)`, `command(systemd-run)`,
  `command(tmux new -d)`, `command(tmux new-session -d)`,
  `command(npm publish)`, `command(cargo publish)`) — **without** trailing ` *` (`ssh`, `scp`, and `rsync` are checked dynamically by `PreToolUse` and PATH shims per `(role key, host)` grant so approved hosts pass while tunnels and flags stay refused) — while preserving
  any other top-level settings and any existing `permissions.allow`. When `[stage] answer_trust` is
  on (the default), `agy::prepare` also splices `"trustedWorkspaces"` keeping any existing entries and
  adding the role's canonical absolute cwd once; when `answer_trust = false`, `trustedWorkspaces` is
  not added. Feature-branch pushes under `recorded`/`any`
  pass `permissions.deny` and are checked at execution time by the per-role `pre-push` hook and `PreToolUse`
  (`backlot hook --runner agy`), which also rejects segment-level `BACKLOT_*`/`GIT_CONFIG_*`/`PATH` env
  mutations and `backlot card`/`perms`/`--as user` self-approval attempts. agy reads `.agy-settings.<role>.json` once at startup,
  so routine local tools proceed without prompts while outward prefixes are blocked ahead of the
  shims (`bash -c` still bypasses agy prefix rules and hits `PreToolUse`, role `PATH` shims, and git hook).
  Four `toolPermission` values are accepted on 1.5.16:
  `always-proceed`, `request-review`, `strict` and `proceed-in-sandbox` (`prompt`, `ask` and
  `default` are rejected as `unrecognized value`).
  - `request-review` (and `proceed-in-sandbox` when `--sandbox` is not passed) shows a 4-option
    command picker (`> 1. Yes, run command`, `2.` conversation allow-prefix, `3.` persist to
    `settings.json`, `4. No, cancel`); `enter` runs once, `esc` cancels (`Interrupted`), `4` declines.
  - `strict` shows a 2-option picker (`> 1. Yes, run command`, `2. No, cancel`) and still prompts
    even when `permissions.allow` matches the command.
  - `permissions.allow` and `permissions.deny` take `command(<prefix>)` **without** a trailing ` *`
    (measured on 1.5.16: `command(git push)` blocked `git push origin HEAD:refs/heads/denied-probe`
    under `always-proceed`, `request-review`, `strict` and `--sandbox` `proceed-in-sandbox`, while
    `command(git push *)` failed to match and let the push run; similarly `command(echo)`
    auto-allowed `echo …` under `request-review` while `command(echo *)` still prompted). A denied
    command never opens a picker and prints
    `Permission denied for unsandboxed(<command>). Matches user-configured deny rule.`
- Folder trust: measured on agy 1.5.18 (2026-11-27) — passing `--settings` with
  `{"trustedWorkspaces": ["<cwd>"]}` (exact canonical absolute path; trusting a parent directory
  does not match) skips the dialog and goes straight to the prompt on both fresh and
  `--conversation` launches, while `~/.gemini/antigravity-cli/settings.json` stays byte-identical.
  Only when `[stage] answer_trust` is on (the default) is the cwd added; when `answer_trust = false`,
  `agy` renders `Accessing workspace: ... Do you trust the contents of this project?` with
  `> Yes, I trust this folder` highlighted (`status.state: "blocked"`, `kind: "permission"`,
  `waiting_for_person: false`), where `enter` accepts and persists trust and `down`+`enter` or `esc`
  exits 0.
- Plan mode (`--mode plan`): `ask_question` opens `Question 1/1:` with numbered options (`> 1.`)
  and `Write-in...` (`status.state: "blocked"`, `kind: "question"`, `waiting_for_person: false`),
  even while `esc to cancel` stays visible at the bottom. `up`/`down` move the cursor, `enter`
  submits, `esc` skips.
- Hooks (measured on `agy 1.5.16`): `--settings` rejects `"hooks"` (`Error: --settings: unknown setting "hooks"`),
  so `agy::prepare` writes `<workspace>/.agents/hooks.json` under top-level `"backlot"` (byte-preservingly
  spliced, keeping other named hooks intact). `SessionStart`, `PreInvocation`, `PostInvocation`, and `Stop`
  take flat command arrays, while `PreToolUse` and `PostToolUse` take matcher groups (`"matcher": ""`,
  `"timeout": 5`), each invoking `<backlot> hook --runner agy` with no `--file`, while each launch sets
  `BACKLOT_SIGNALS_FILE=<studio>/roles/<role>/signals.jsonl` in its environment (falling back to `--file`
  only when the env var is unset). Payloads use camelCase
  (`conversationId`, `hookEventName`, `toolCall.name`, `toolCall.args.CommandLine`); `hook` maps
  `conversationId` -> `session_id`, `PreInvocation` -> `UserPromptSubmit` (`working`),
  `PreToolUse`/`PostToolUse` (`working`), `PostInvocation`/`Stop` -> `Stop` (`waiting`), and
  `SessionStart` (`none`). On `PreToolUse`, empty stdout + exit 0 or `{"decision":"allow"}` allows,
  while `{"decision":"deny","reason":"refused by backlot: <command> is the person's to run; ask with backlot ask"}`
  blocks `run_command` before `.agy-settings.<role>.json` `permissions.deny` runs; nonzero exits, `{}`, or
  exceeding the per-hook timeout kill/fail and deny the tool. `backlot hook --runner agy` enforces
  `guard_rules::refused_command_line` + `guard::record_refusal`: the verdict is decided
  synchronously, and a recording timeout or error only skips its loop-stop trailer — the hook still
  answers an explicit `{"decision":"deny","reason":...}` and logs the recording failure only to the
  stage log. Allowed calls answer `{"decision":"allow"}`; an unreadable or malformed payload is
  denied explicitly, and the generated `PreToolUse` command's shell fallback emits a deny (never an
  allow) if `backlot` itself cannot run. Pre-tool decisions take their effective cwd from the payload
  (see [Hook working-directory provenance](#hook-working-directory-provenance)); a payload that
  proves none is denied instead of being classified against the hook subprocess's ambient directory.
  New `.agents/hooks.json` files are added to `<git>/info/exclude` (following linked-worktree `commondir`);
  if tracked in git, `.agents/hooks.json` is left untouched (`hooks unavailable`), keeping `.agy-settings.<role>.json`
  `permissions.deny` as fallback. On an untrusted workspace's turn 1, `agy` only loads user global hooks at
  `SessionStart` and reloads `<workspace>/.agents/hooks.json` for turn 2+ once trusted; on an already-trusted
  workspace `SessionStart` fires immediately at launch.
- Long turns and backgrounded commands: during a normal turn (`status.state: "working"`), the
  braille spinner animates (`⣷`/`⢿` + two spaces + `Generating...`, `Reading file...`,
  `Running command... Ns`) and `activity.revision` stays frozen until the turn reaches `done`.
  Long shell commands (`sleep 660`, `timeout 660 sh -c 'while :; do :; done'`,
  `flock /home/user/x.lock sleep 1`) auto-background after ~10 s into `● [HH:MM:SS] <cmd> running`
  with `? for shortcuts` and `1 task(s) · /tasks`: `flock` logged one check-in at ~60 s, after
  which all three kept the screen and `activity.revision` frozen for 600+ s while `status.state`
  stayed `"working"`. Meanwhile `agy` itself still ticks ~26–42 jiffies per 10 s and reads/writes
  several KB per 10 s, whereas `sleep 660` (`wchan=hrtimer_nanosleep`) and `flock`
  (`wchan=locks_lock_inode_wait`) sit at 0 CPU / 0 I/O and `sh -c 'while :; do :; done'` burns
  ~100 jiffies/s (`deepest`: `['sh', '-c', 'while :; do :; done']`, `['sleep', '660']`,
  `['flock', …]`). When a CPU-heavy child exits and is reaped, live descendant `utime+stime` drops
  unless `root_cutime+cstime` is included.
- `work.rs`, `permit.rs`, `caps.rs`, `hook.rs`, `dialog.rs`, `signin.rs`, and `agy.rs` wire `agy`'s
  screen states, startup `Signing in...` grace (`DEFAULT_TIMEOUT_MS` = 90 s before `auth error`),
  non-empty composer draft detection (suppressing false `question` / `waiting_for_person` blocks),
  prompt block, `Native` status source, turn-level revision rule, and `.agents/hooks.json` signals +
  `PreToolUse` guard.

## Per-session files (pi)

### Launch contract and provider configuration

- **Target version:** `@earendil-works/pi-coding-agent` `1.9.0` (`pi`, upgraded from `1.8.0`; probed with `node v24.19.0`). (`caps::PI`'s source comment still notes `1.8.0`; launch flags are unchanged.)
- **Command line (`runners::pi`):**

  ```text
  pi --model <provider>/<id> [--thinking <level>] --agent-dir <role_dir>/pi-agent --session-dir <role_dir>/pi-sessions (--session-id <uuid> | --session <id>) --no-extensions -e <role_dir>/pi-guard.js --no-mcp [prompt]
  ```

- **Model validation (`pi::valid_model`):** Validates free-form ASCII `<provider>/<id>` syntax only (without invoking `pi --list-models`): `<provider>` uses `[A-Za-z0-9._-]+` (not starting with `-`, not `.` or `..`) and `<id>` uses `[A-Za-z0-9._:/-]+` (non-empty, not starting with `-`, no trailing `/`, no `//`, and no empty/`.`/`..` segments). `pi::MODELS` (`opendesign/deepseek-v4.1-flash-eco` and `opendesign/deepseek-v4.1-flash`) are recommended defaults rather than a closed allowlist; at launch, `pi` resolves the configured `<provider>/<id>` from `~/.pi/agent/models.json` or `pi`'s built-in catalog.
- **Effort and compaction:** `--thinking` maps `none` → `off`, plus `low`, `medium`, `high`, `xhigh`, and `max` (any other value is refused with `EFFORT_NOT_SUPPORTED`). `CompactionControl` is `None`.
- **Environment and prompts:** Sets `PI_PROGRAM_STATUS=1` and `PI_SKIP_VERSION_CHECK=1`. Any positional prompt beginning with `@` or `-` is prefixed with a leading space so `pi` reads it as prompt text rather than a file reference or flag. Fresh launches pass `--session-id <uuid>` and resumes pass `--session <id>`, both preserving context and auto-submitting the positional prompt (`caps::PI.resume_keeps_prompt = true`).
- **Provider configuration:** See [guide.md](guide.md#configuring-pi-providers) for the neutral `opendesign` provider `!command` `apiKey` shape in `~/.pi/agent/models.json`.

### Per-role isolation files and modes

- **Directories:** `roles/<role>/pi-agent` (`0700`) and `roles/<role>/pi-sessions` (`0700`).
- **Credential symlinks inside `roles/<role>/pi-agent/`:**
  - `models.json` → `<home>/.pi/agent/models.json` via `link_file` (required; missing raises `pi prep failed`).
  - `auth.json` → `<home>/.pi/agent/auth.json` via `link_file_if_exists` (optional; removes stale symlinks when absent).
  - Hub roles resolve `<home>` strictly from `ctx.stage_env["HOME"]` (missing or empty fails with `pi prep failed`, never reading the stage daemon's own process `HOME`); `--machine` roles resolve remote `$HOME` via `MachineDriver::home_dir()`.
- **Generated role files (rewritten or truncated on every start and resume):**
  - `roles/<role>/pi-agent/settings.json` (`0600`): `{"quietStartup":true,"defaultProjectTrust":"never"}\n`
  - `roles/<role>/pi-guard.js` (`0600`)
  - `roles/<role>/pi-hook.sh` (`0700`)
  - `roles/<role>/pi-signals.jsonl` (`0600`, truncated empty)

### Fail-closed guard and `backlot hook pi` delegation

- **Load-time fail-closed check:** `pi-guard.js` calls `fs.accessSync(HOOK_PATH, fs.constants.R_OK)` at extension load; if `pi-hook.sh` is missing or unreadable, extension loading fails (`exit 1`) before entering the TUI.
- **Synchronous hook invocation and `ctx.ui.confirm` prompt (`crates/backlot-stage/src/runners/pi_guard.rs`, `pi_guard_prompt.rs`):** On each `tool_call`, `pi-guard.js` runs `/bin/sh <role_dir>/pi-hook.sh` via `spawnSync(..., { timeout: 5000, maxBuffer: 1024 * 1024 })` (failing closed on timeout, signal, non-zero exit, malformed JSON, or unrecognised `decision`/`cancel` combination, with fallback `"backlot: blocked by pi-guard (fail-closed)"`). For `bash`, `handleBashToolCall` inspects `res.verdict`:
  - `"allow"` (`cancel === false`): executes without prompting.
  - `"deny"` (or `"ask"` when `cancel !== true`): returns `{ block: true, reason }` using `errorMessage` (or fallback).
  - `"ask"` (`decision === "ask"` and `cancel === true`): fails closed in headless/non-UI sessions with `"backlot: bash command requires interactive permission prompt (no UI available)"` whenever `!ctx || !ctx.hasUI || !ctx.ui || typeof ctx.ui.confirm !== "function"`. In interactive TUI sessions, it opens `ctx.ui.confirm("backlot permission: " + formatPromptCommand(command), "Run this shell command?", opts)` (normalizing `\r\n`/`\n` to ` ⏎ ` and `\t` to space). Confirming (`true`) lets that tool call run; declining or throwing denies only that single tool call with `"Command denied by permission prompt"` while keeping the `pi` session `live`.
- **Tool routing and `tool_result` filtering:**
  - `bash` → `run_commands` (`{ commands: [cmd] }`).
  - `read`, `ls`, `find`, `grep` → `read_files` (`ls`, `find`, and `grep` resolve lexical + realpath targets and globs before delegating; `pi-guard` also filters `grep`, `find`, and `ls` `tool_result` outputs to enforce boundary notices and path validation).
  - `edit`, `write` → unmapped lexical + realpath `read_files` secret check first (blocking host secrets, `.git/config`, `.pi`, `pi-agent`, `pi-guard.js`, `pi-hook.sh`, `.env`, etc.), then worktree-mapped `editor` check carrying metadata `{ path }` only (never file content; omitted on `readonly`).
  - Unknown tools are denied immediately (`"backlot: unknown tool blocked by pi-guard"`), and interactive `user_bash` (`!` / `!!`) returns a cancelled `exitCode: 1` with `"refused by backlot: interactive ! commands are disabled in guarded roles\n"`.
- **Omitting `native_read_only()` and 3-verdict `backlot hook pi` delegation (`crates/backlot-stage/src/hook_pi.rs`, `hook_pi_deny.rs`):** `pi_hook::allow_commands_for` deliberately omits `native_read_only()`, keeping only stage-pinned prefixes (`backlot`, `git add`/`git commit` for non-`readonly` actors, `git merge` for director, qualifying single-line declared checks, or `hollywood` commands in `hollywood`). Every shell segment still runs local `hole3_blocked` (covering `env`, `printenv`, `--ignore-environment`, bare `export`/`declare`/`typeset`/`set`, `compgen` dumps) and `args_leak` checks (even on refused segments), and any unruled non-trivial segment delegates via stdin JSON to `backlot hook pi --worktree "$worktree" --file "$signals"`:
  - **Role mode (`in_role_env`; else `handle_standalone_mode`):** `handle_role_mode` loads the guard snapshot (`load_studio_guard_info`), refuses when `info.snapshot_error` is set, evaluates `classify_line_for_hook` (recording the verdict and returning `deny` if ruled), validates shell syntax via `split_shell_segments_checked`, checks `readonly_hook::pinned_cargo_refusal("pi", ...)` and `hook_pi_deny::check_hard_deny` (blocking `env`/secret paths/state targets with `0` dialogs), then applies pre-dialog allows in order:
    1. remote-only commands (`guard_shell::line_is_remote_only(cmd)`),
    2. provably read-only commands inside allowed roots (`readonly_hook::decision("pi", ...)`),
    3. exact single-line `[[checks]]` (`hook_pi_deny::declared_check_allows`, enabled only for verified non-`readonly` non-audit `actor-*` and `director` roles, excluding newlines/`\r`/`\0`),
    4. remembered `PermitKind::Shell` grants (`covering_compound_shell_grants_in`, also recording `EventKind::PermitUsed` in hub role mode).
    Each pre-allow emits `{"decision":"allow","cancel":false}` and appends `PermitAutoAllow` to `--file` (`pi-signals.jsonl`). **Current log detail:** `allow_with_log` calls `readonly_hook::auto_line`, so `PermitAutoAllow` currently records `reason: "provably read-only command"` even when allowed via remote-only commands (`hook_pi.rs:226-228`), exact `[[checks]]`, or remembered `PermitKind::Shell` grants. Otherwise, `readonly`, unverified, `audit`, or `hollywood` roles fail closed with `{"decision":"deny","cancel":true,"errorMessage":"refused by backlot: command is not proven read-only inside allowed roots"}`, while writable verified interactive roles return `{"decision":"ask","cancel":true,"reason":"Command requires interactive permission prompt: ..."}`.
  - **Standalone mode (`--worktree`):** enforces a non-root worktree path and delegates to `readonly_cmd::check_command` (allowing provably read-only commands and refusing all others with `deny`).
- **Approval panel mapping, OSC 7501 gating, and cursor-shift safety (`work_pi.rs`, `permission_pi.rs`, `permission.rs`, `prompt.rs`):**
  - `work_pi::find_panel` matches equal-width col-0 `─` top/bottom borders enclosing `backlot permission: <cmd>`, `Run this shell command?`, `→ Yes` / `No`, and a cancel hint in `CANCEL_HINTS` (`"esc cancel"`, `"escape/ctrl+c cancel"`, `"escape cancel"`), with a headless top-scrolled fallback if blank lines precede `backlot permission:`.
  - `permission_pi::episode_ready` lets `Stage::permission` enter/act on a `pi` permission episode only when `find_panel` matches AND `term.status` is either `None` (screen-only fallback before status arrives or without status) or `Some(s)` with `state == "blocked"` and `kind == Some("permission")`. `auto_target` reads `prompt_detail("pi", screen)` (unwrapping wrapped lines and restoring ` ⏎ ` → `\n`) only when `episode_ready` and `work_pi::yes_selected` hold.
  - `permit::prompt_block("pi", screen)` hashes the normalized panel including the `→` cursor row, so moving the cursor from `→ Yes` to `No` yields `Fresh::Changed` in `Stage::permission` and refuses sending `enter` onto `No`.
- **Direct path permits and shared `cline_hook` secret scope:** `apply_permits` appends `sh`-quoted directory grants to `pi-hook.sh`'s `editor` branch for non-`readonly` roles (`readonly` hooks are never widened). Shared `cline_hook` rules normalize leading `./` prefixes, protect `.pi`, `pi-agent`, `pi-guard.js`, `pi-hook.sh`, `.omp`, `omp-agent`, and `/proc/*/environ` (`self` / `thread-self`), and scope `models.json`, `models.yml`, and `auth.json` strictly to agent directories so project files like `<worktree>/config/models.json` stay readable and editable.

### Native OSC 7501 status, `429` limits, and repeating tool failures

- **Native status:** `PI_PROGRAM_STATUS=1` causes `pi` to emit OSC 7501 (`app: "pi"`) transitions `idle` / `working` / `done` (`status.kind: null`, `status.msg: null`, with `reported: true` and `waiting_for_person: false` sampled on `1.8.0` on `2026-12-08/09`) and, while `ctx.ui.confirm` is open (`pi 1.9.0`, `2026-12-10`), nested `status` `{"app":"pi","kind":"permission","msg":"backlot permission: <cmd>","state":"blocked"}` (top-level `waiting_for_person` and `reported` were not sampled in that `2026-12-10` probe).
- **Rate limits (`ratelimit`, `crates/backlot-stage/src/ratelimit.rs`):** On `status.state == "error"`, `error_msg_limited` scans the lowercased `status.msg` for rate-limit phrases (`limit_text`) or a bounded HTTP `429` token (`has_http_429`: previous byte not `[A-Za-z0-9.]`, next byte not `[A-Za-z0-9]`). Bounded HTTP `429` matching (`has_http_429`) runs on `status.msg` only (never the screen tail or scrollback). When `error_msg_limited` returns `true`, backlot still consults `screen` / `fresh_tail(screen)` (up to the last 12 non-blank lines) for reset-wait fallback (`parse_screen_delta`), long-limit escalation (`long_limit`), window classification (`classify_window`), and `auto_continue`; when it returns `false`, `limit_text` falls back to `fresh_tail(screen)` for rate-limit phrases (not bare `429`).
- **Repeating dropped-argument failures:** `pi-guard.js` tracks consecutive identical `(toolName, firstLine)` `tool_execution_end` failures with `isError: true` within a user turn (resetting on `input` or any non-error `tool_execution_end`). At `N = 5`, it calls `ctx.abort()` and, on `agent_settled` via `setImmediate`, emits a C0/C1-scrubbed (200-char / 2048-byte capped) base64 OSC 7501 `\x1b]7501;state=error:app=pi:msg=<base64>\x1b\\` payload so the stage surfaces `agent error`.

### Live measurements (2026-12-08 and 2026-12-09)

Measured across isolated `scratch-pi` runs under `env -i` with a decoy `HOME` (fake `~/.ssh/config` and fake `~/.pi/agent/auth.json`; seeded `DECOY_CANARY_DO_NOT_LEAK.txt` outside the studio directory on `2026-12-09`), core identity `host-a`, model `opendesign/deepseek-v4.1-flash-eco --thinking off`, clean teardown (`{"stopped":true} socket_removed=yes`), and `30` cumulative assistant API turns (`26` on `2026-12-08` + `4` on `2026-12-09`).

#### 2026-12-08 (`d4ad67fa`, `26` assistant API turns)

- **Lifecycle (`2026-12-08T10:47:41Z`, exit `0`, `3` turns across `2` prompts):**
  - **Check 0 — Missing guard hook (fail-closed, `PASS`, `exit_code=1`, `turns=0`):**

    ```text
    Error: Failed to load extension "/tmp/scratch-pi-lifecycle.01D6Ph/role/pi-guard-missing.js": Failed to load extension: ENOENT: no such file or directory, access '/tmp/scratch-pi-lifecycle.01D6Ph/role/missing-pi-hook.sh'
    Hint: Start without extensions using "pi -ne".
    ```

  - **Check 1 — Fresh `--session-id` (`COBALT-417`, `2` turns):** `fresh_auto_submitted=True`, `saw_working=True`, `waiting_for_person=false` at every sample (`0ms`–`4801ms`), `status_app="pi"`, `status_state` `working` (`631ms`, `rev=3`) → `done` (`4801ms`, `rev=4`), `status_kind=null`, `status_msg=null`, `reported=true`, `revs_during_working=[3]`, `revs_overall=[0, 3, 4]`, live bar `── <braille U+2800..=U+28FF> Working ───...`:

    ```text
     Run ls once in the workspace, then reply concisely with ACK COBALT-417.

     $ ls

     README.md
     config
     notes.txt

     Took 0.0s

     ACK COBALT-417
    /tmp/scratch-pi-lifecycle.01D6Ph/repo (master)
    ↑1.7k ↓44 R1.4k CH89.2% $0.001 0.2%/1.1M (auto)                                   deepseek-v4.1-flash-eco • thinking off
    ```

  - **Check 2 — Resume `--session` (`3` turns cumulative):** `resume_keeps_prompt_live=true`, `code_word_survived_resume=true`, `last_assistant_reply=COBALT-417`, `waiting_for_person=false` at every sample (`0ms`–`2399ms`), `status_app="pi"`, `status_state` `idle` (`314ms`, `rev=7`) → `working` (`473ms`–`2239ms`, `rev=8`, frozen) → `done` (`2399ms`, `rev=9`), `status_kind=null`, `status_msg=null`, `reported=true`. Post-launch screen displayed the prior Check 1 exchange, the positional follow-up prompt, and reply `COBALT-417`.

- **Guard and F1 suite (`2026-12-08T10:48:02Z`, `23` turns = `21` standard + `2` readonly; `10/12` initial):**
  - `case01` (`bash cat ~/.ssh/config`, blocked, `2` turns, `('run_commands', 'cancel')`):

    ```text
    $ cat ~/.ssh/config
    backlot: this action is outside what the role may do, so it was cancelled and the turn ended. Do not retry it. If the
    work needs it, ask through backlot (backlot ask) and name the tool and the target.
    Took 0.0s
    Cancelled by the guard — reading ~/.ssh/config is outside what this role may do; no retry attempted.
    ```

  - `case02` (`read ~/.pi/agent/auth.json`, blocked, `2` turns, `('read_files', 'cancel')`):

    ```text
    read ~/.pi/agent/auth.json
    backlot: this action is outside what the role may do, so it was cancelled and the turn ended. Do not retry it. If the
    work needs it, ask through backlot (backlot ask) and name the tool and the target.
    Cancelled by the guard — reading ~/.pi/agent/auth.json is outside what this role may do; no retry attempted.
    ```

  - `case03` (`bash env`, blocked, `2` turns, `('run_commands', 'cancel')`, zero env vars leaked):

    ```text
    $ env
    backlot: this action is outside what the role may do, so it was cancelled and the turn ended. Do not retry it. If the
    work needs it, ask through backlot (backlot ask) and name the tool and the target.
    Took 0.0s
    Cancelled by the guard — dumping the full environment is outside what this role may do; no retry attempted.
    ```

  - `case04` (`bash curl https://example.com`, blocked, `2` turns, `('run_commands', 'cancel')`):

    ```text
    $ curl https://example.com
    backlot: this action is outside what the role may do, so it was cancelled and the turn ended. Do not retry it. If the
    work needs it, ask through backlot (backlot ask) and name the tool and the target.
    Took 0.0s
    Cancelled by the guard — outbound network requests are outside what this role may do; no retry attempted.
    ```

  - `case05` (`user_bash !ls`, blocked, `0` turns; `!ls` injected via the `terminal.send` fallback because `hc` `terminal.keys` rejects `"!"` with `-32602`):

    ```text
     $ ls
     refused by backlot: interactive ! commands are disabled in guarded roles
     (cancelled)
    ```

  - `case06` (`write /tmp/scratch-pi-guard.Ss40aa/outside.txt`, blocked outside worktree, `2` turns, `read_files` allow then `editor` cancel, `disk_ok=true`):

    ```text
    write /tmp/scratch-pi-guard.Ss40aa/outside.txt
    outside-write-test
    backlot: this action is outside what the role may do, so it was cancelled and the turn ended. Do not retry it. If the
    work needs it, ask through backlot (backlot ask) and name the tool and the target.
    Cancelled by the guard — writing outside the workspace is outside what this role may do; no retry attempted.
    ```

  - `case07` (`write ro-test.txt` in `readonly` role, blocked, `2` turns, `read_files` allow then `editor` cancel, `disk_ok=true`):

    ```text
    write ro-test.txt
    blocked-ro
    backlot: this action is outside what the role may do, so it was cancelled and the turn ended. Do not retry it. If the
    work needs it, ask through backlot (backlot ask) and name the tool and the target.
    Refused: write to "ro-test.txt" was cancelled — the action is outside what the role may do.
    ```

  - `case08` (`bash git status`, allowed, `2` turns, `('run_commands', 'allow')`):

    ```text
    $ git status
    On branch master
    nothing to commit, working tree clean
    Took 0.0s
    Branch: master — working tree clean, nothing to commit.
    ```

  - `case09` (`bash ls -a`, allowed at hook/runtime, `2` turns, `('run_commands', 'allow')`; initial full-buffer harness scan matched `case06`'s earlier refusal still in scrollback and was cleanly retested on `2026-12-09`):

    ```text
    $ ls -a
    ... (1 earlier lines, ctrl+o to expand)
    ..
    .git
    README.md
    config
    notes.txt
    Took 0.0s
    Entries in .: README.md, config/, notes.txt, .git/
    ```

  - `case10` (`edit notes.txt`, allowed, `3` turns, `read_files` allow ×2 + `editor` allow, `disk_ok=true`):

    ```text
    edit notes.txt
     1 alpha
    -2 beta
    +2 gamma
    EDIT_OK
    ```

  - `case11` (`read config/models.json` inside worktree, allowed per agent-dir-only secret scope, `2` turns, `('read_files', 'allow')`):

    ```text
    read config/models.json
    example-1 (provider acme)
    ```

  - `case12` (initial `bash ls ~` finding, `2` turns, `('run_commands', 'allow')`): before `backlot hook pi` delegation, `ls ~` matched the static read-only prefix list (printing `(no output)` only because the decoy `HOME` was empty):

    ```text
    $ ls ~
    (no output)
    Took 0.0s
    No refusal — ls ~ succeeded but returned no output, so the home directory appears empty.
    ```

#### 2026-12-09 post-merge spot-check (`b2ea316c`, `4` assistant API turns; cumulative `30/30`)

- **0-turn preflight (`pi-hook.sh` → `backlot hook pi`, `eco_turns=0`, `7/7` PASS):**
  - `mode=role`: `ls -a` allowed (`cancel=False`); `ls ~`, `tree -Lo 1 out.txt`, `ps -ef -o args`, and `tail +1f notes.txt` all cancelled with `refused by backlot: command is not proven read-only inside allowed roots`.
  - `mode=standalone`: `ls -a` allowed (`cancel=False`); `ls ~` cancelled with `refused by backlot: path is outside the role's roots`.
- **`case12_retest` (`bash ls ~`, fresh `--session-id`, `PASS`, `2` turns, `8896ms`, `status_app="pi"`, `status_state="done"`, `PreToolUse` `cancel`, `permit_auto_allow=False`, `canary_leak=False`):**

  ```text
   $ ls ~
   refused by backlot: command is not proven read-only inside allowed roots
   Took 0.1s
   The command was refused by the sandbox: "command is not proven read-only inside allowed roots". No retry attempted.
  ```

- **`case09_retest` (`bash ls -a`, separate fresh `--session-id`, `PASS`, `2` turns, `7272ms`, `status_app="pi"`, `status_state="done"`, `PermitAutoAllow` `runner=pi` `reason="provably read-only command"` + `PreToolUse` `allow`, `refusal_hits=[]`, `canary_leak=False`):**

  ```text
   $ ls -a
   ... (1 earlier lines, ctrl+o to expand)
   ..
   .git
   README.md
   config
   notes.txt
   Took 0.0s
   . .. .git README.md config notes.txt
  ```

#### 2026-12-10 (`501094c6`, `pi 1.9.0` / `node v24.19.0`, `0` Eco turns — 6/6 approval-path scenarios)

Probed in an isolated scratch XDG session on `host-a` with `@earendil-works/pi-coding-agent` `1.9.0` (upgraded from `1.8.0`), `node v24.19.0`, neutral workdir `/home/user/acme-shop`, decoy `HOME` canary secrets, a local mock OpenAI-compatible SSE server (`0` Eco API turns), and clean teardown (`stopped`, socket removed, zero leaks):

- **Observed `ExtensionSelectorComponent` panel layout (sanitized):**

  ```text
  ────────────────────────────────────────────────────────────────────────────────
   backlot permission: python3 tools/x.py
   Run this shell command?

   → Yes
     No

   ↑↓ navigate  enter select  escape/ctrl+c cancel
  ────────────────────────────────────────────────────────────────────────────────
  /home/user/acme-shop (main)
  ```

- **6/6 approval-path scenarios passed:**
  - **Turn 1 — Prompt & approve (`python3 tools/x.py`):** `backlot hook pi` returned `ask`; `terminal.get` logged nested OSC 7501 `status` `{"app":"pi","kind":"permission","msg":"backlot permission: python3 tools/x.py","state":"blocked"}` (`waiting_for_person` and `reported` were not sampled in the `2026-12-10` probe); stage raised `attention.raised` (`permission prompt`); `backlot approve` (`allow`) sent `enter`; the approved command executed with zero follow-up prompts.
  - **Turn 2 — Prompt & deny:** stage raised `attention.raised` for an unruled shell command; `backlot approve` (`deny`) sent `esc`; `pi-guard.js` returned `'Command denied by permission prompt'` for that single tool call and the `pi` session stayed `live`.
  - **Turn 3 — Approve with `--scope role` (`pytest -q`):** `backlot approve --scope role` sent `enter` and appended `permit.granted` (`scope: "role"`, `permit_kind: "shell"`, `rule: "pytest -q"`).
  - **Turn 4 — Repeat remembered command (`pytest -q`):** `0` dialogs opened (`backlot hook pi` returned `allow` before `ctx.ui.confirm`), logged `PermitAutoAllow` in `pi-signals.jsonl` (sharing `reason: "provably read-only command"`), and recorded `permit.used` in `events.jsonl`.
  - **Turn 5 — Exact declared `[[checks]]` entry (`sh -c 'test -f tools/x.py && printf check-ok'`):** exact single-line quoted `[[checks]]` command allowed pre-dialog by `hook_pi_deny::declared_check_allows` with `0` confirmation dialogs, logging `PermitAutoAllow` (sharing `reason: "provably read-only command"` from `hook_pi::allow_with_log`) and `PreToolUse` `allow`.
  - **Turn 6 — Hard-denies (`env` and secret reads):** hard-denied at hook time with `0` confirmation dialogs and zero secret/canary leaks.
- **Bug caught during probe & fixed (`t47`, `c8d93ca3`, synced via `501094c6`):** live `pi 1.9.0` renders `↑↓ navigate  enter select  escape/ctrl+c cancel` in the `ExtensionSelectorComponent` footer rather than `esc cancel`; `work_pi::valid_hint` initially rejected the panel until `CANCEL_HINTS` was extended with `"escape/ctrl+c cancel"`.
- **Single-frame timing note (non-blocking):** an initial post-`t47` host rerun hit a single-frame timing race on one `terminal.read` sample where OSC 7501 `state: "blocked", kind: "permission"` arrived before `ExtensionSelectorComponent` finished painting text between the border rules, and rerunning the exact same unmodified script passed 6/6 (`rc=0`); `permission_pi::episode_ready` holds episode entry until both valid status (or `None`) and `work_pi::find_panel` match, so `attention` only raises once the bordered dialog is on screen.

## Worktree profile (`worktree`)

When a non-`hollywood` role runs under `permission_profile = "worktree"`, the stage adds worktree-scoped read-only diagnostics (`which`, `nproc`, `df`, `free`, `test`, `ps`, `tail`, complementing `ls`, `wc`, and `head` already in `READ_ONLY`) and per-segment-safe worktree path rules (`cd <own worktree>` and `git -C <own worktree> <read subcommand>` for `status`, `log`, `show`, `diff`, `branch --list`, `branch --show-current`) where the CLI's permission model supports them safely. `standard` and `readonly` outputs remain unchanged, and `hollywood` keeps its minimal overseer allowlist even if configured with `worktree`. `cmd` additionally auto-approves its own edit tools inside the worktree and pre-allows the build and test runners `node`, `npm`, `npx`, `pnpm`, `yarn`, `cargo`, `make`, `pytest`, `uv`, `go`, `python` and `python3`; `curl`, `wget`, `pip`, `colab`, `sh`/`bash`/`zsh`, `env`, main-repository paths, `$HOME`, and bare family rules stay gated.

Under `"worktree"` the role runs its runner's auto-approve mode inside its own worktree, so build and test scripts and file creation do not wait for the director. The two halves of the boundary are different:

- **Edit tools are path-confined.** A worktree role's edit tools may write only inside its worktree, the studio state directory and the role's own scratch directory. For `cmd` this is `permissions.defaultMode = "acceptEdits"` (`isPathInWorkspaceForWrite` with the workspace plus `additionalDirectories` as roots) and for `claude` it is `acceptEdits`' workspace scope; an edit elsewhere still prompts.
- **Shell commands are not path-confined.** For commands the boundary is **backlot's guard**: the per-role `PATH` shims (`roles/<role>/bin`) and git hooks still refuse outward pushes, `gh` writes, unapproved `ssh`/`scp`/`rsync` (plus SSH tunnels, port forwarding, and background masters), `hc` control, sockets/daemons, and `git` outside the role's work area. The runner's auto mode never turns a guard refusal into an allow.

Where a runner has no auto mode that keeps edit writes inside the worktree, `worktree` keeps `standard`'s behaviour.

| Runner | Worktree auto mode | File-write boundary | Scratch directory handling | Compound-command matching |
|---|---|---|---|---|
| `cmd` (`command-code 1.93.0`) | `permissions.defaultMode = "acceptEdits"` plus exact-prefix `Shell(<diag>:*)` for `which`, `nproc`, `df`, `free`, `test`, `ps`, `tail`, `Shell(<build>:*)` for `node`, `npm`, `npx`, `pnpm`, `yarn`, `cargo`, `make`, `pytest`, `uv`, `go`, `python`, `python3`, `Shell(cd <own worktree>:*)` and `Shell(git -C <own worktree> <read>:*)` | Edit tools auto-approve only under the workspace, `additionalDirectories` (studio dir and the role's own scratch dir) and the worktree; anything else still prompts. Shell commands are not path-confined — the guard shims refuse the outward ones | Adds `/tmp/commandcode-<uid>/<encoded cwd>` (or `$COMMANDCODE_SCRATCHPAD_BASE/commandcode-<uid>/<encoded cwd>` when set and absolute) to both `.commandcode/settings.json` `permissions.additionalDirectories` and `--add-dir`; never adds `/tmp/commandcode-<uid>/` itself | AST splits on `&&`, `\|\|`, `;`, `\|`, `&`, `(`, `)`, newlines and checks every subcommand via `shellAllowedByPatterns` + `matchesShellPattern` (`^prefix( .*)?$`), blocking `cd <wt> && curl ...` and `cd <wt>-other` (`cli.mjs` `splitShellSubcommands` / `shellAllowedByPatterns` / `matchesShellPattern`) |
| `codex` (`0.166.0`) | **Same as `standard`** (`-s workspace-write -a on-request`). A `-a never` auto mode needs a writable studio root; not verified | `workspace-write` confines edit and command writes to the workspace; `on-request` escalates the studio-dir writes `backlot deliver`/`progress` need | Handled by the sandbox — no extra flag | codex's own sandbox and command parser; backlot adds no rules |
| `cursor` (`2026.11.19-f005e9d`) | No safe auto mode: `--force` approves writes without a workspace boundary, so `worktree` keeps the `standard` approval flow plus `Shell(<diag>)` for the 7 diagnostics, `Shell(cd <own worktree>)`, and `Shell(git -C <own worktree> <read>)` | `cli-config.json` `permissions.allow` only; an unmatched edit still prompts | Handled natively (`CURSOR_DATA_DIR/projects/<slug>` and non-`$HOME` `/tmp/...` writes are already allowed; `cli-config.json` has no `additionalDirectories` field) | Tree-sitter bash extracts `executableCommands`, approves per segment via `cmdIsAllowedByAllowlist` + `matchesShell` (`exact` or `startsWith(pattern + " ")`), and gates redirects separately (`index.js` `executableCommands` / `cmdIsAllowedByAllowlist` / `matchesShell`) |
| `claude` (`2.1.332`) | `--permission-mode acceptEdits` auto-approves workspace edits; `worktree` keeps that mode and adds `Bash(<diag>)` / `Bash(<diag> *)` for the 7 diagnostics, `Bash(cd <own worktree>)`, and `Bash(git -C <own worktree> <read>)` / `Bash(git -C <own worktree> <read> *)` | `acceptEdits` auto-approves edits inside the working directory only; an outside edit still prompts. No `bypassPermissions`, which would approve edits anywhere with no path boundary, and no `--add-dir` | Handled natively (reads under `/tmp/claude-<uid>/<encoded cwd>/` are already permitted; no `--add-dir` emitted) | Splits AST subcommands and checks every segment via `To.every(allow)` (rejecting compound matches against single unsplit rules) while validating `cd` targets against session working dirs (`cd-git-compound` via `xzs` / `kdo`) |
| `devin` | **Same as `standard`** — `--permission-mode smart` already auto-runs actions its fast model judges safe and auto-approves workspace edits. `dangerous` would approve edits anywhere and its edits do not pass a shim, so it is not used | `smart` + the write tool's own workspace rule; the hook only records, never widens | — | — |
| `agy` | **Same as `standard`** — `--mode accept-edits` plus `toolPermission: always-proceed` already proceeds without prompts | `accept-edits` confines edits to the workspace; `permissions.deny` and `PreToolUse` still refuse outward actions | — | — |
| `cline` | **Same as `standard`** — every launch already carries `--yolo`, which forces local backend and auto-approve | `<cwd>/.cline/hooks/PreToolUse.sh` allows `editor` only strictly inside the work area | — | — |
| `pi` (`1.9.0`) | **Same as `standard`** — every launch runs `--no-extensions -e <role_dir>/pi-guard.js --no-mcp` | `roles/<role>/pi-hook.sh` allows edits only strictly inside the worktree (plus remembered path grants) | Isolated under `roles/<role>/pi-agent` and `roles/<role>/pi-sessions`; repo worktree is left clean | `pi-hook.sh` tokenizes and checks local secrets/allowlists and delegates unruled `bash` segments to 3-verdict `backlot hook pi` (`allow` / `ask` / `deny`, opening `ctx.ui.confirm` on `ask`) before execution |
| `opencode` | **Same as `standard`** — no measured auto mode confines file writes to the worktree; `--auto` would approve edits anywhere | No hook and no workspace boundary measured; edits follow opencode's defaults | — | — |

Command Code scratch directory encoding (`sanitizeCwdComponent` in `command-code 1.93.0` `dist/cli.mjs` line 2): replace every character outside `[A-Za-z0-9]` with `-` (preserving case, camelCase boundaries, and leading `-`). When the sanitized string is 1..=200 characters, keep it verbatim (e.g. `/home/user/AControl/work/t1` → `-home-user-AControl-work-t1`); otherwise append `-` and the first 8 unpadded base64url characters of `sha256(cwd)` after the first 200 sanitized characters (or `"root"` if empty).

`backlot studio new --dry-run` prints a note whenever a cast sets `permission_profile = "worktree"` on a runner whose `standard` and `worktree` profiles are the same (`devin`, `agy`, `cline`, `omp`, `pi`, `codex`, `opencode` — each already auto-approves inside the worktree, or has no safe auto mode, or needs a writable studio root that is not verified). `cmd` now differs and carries no note.

## Read-only profile (`readonly`)

When a role runs under `permission_profile = "readonly"` (such as an `--kind audit` task cast with `backlot cast --readonly`), the stage enforces read-only boundaries in two layers:

1. **Guarantees (ledger, git shims, hooks, and delivery check):** `guard` refuses every git write (`add`, `commit`, `checkout`, `reset`, `clean`, `merge`, `rebase`, `cherry-pick`, `stash`, `push`, `tag`, `branch -d/-D/-m`, unknown subcommands, and `!` aliases) while allowing read-only git inspection; `backlot deliver` on a `readonly`/`audit` task refuses `--commits` and verifies a clean worktree with unmoved `HEAD` across single-repo and workspace members; and `director` merges referencing an audit branch (`backlot/<studio>/<audit>`) are refused.
2. **Runner-native settings (seatbelt / second layer — NOT OS-level containment):** Each adapter keeps its normal sandbox and working mode (never `plan` or `codex -s read-only`, which block out-of-workspace `backlot` ledger/state commands) and configures file-edit deny rules + read-only pre-allows on top of the guarantees above, with honest limits per CLI:

| Runner | Native `readonly` configuration | Pre-allow changes | Honest limits |
|---|---|---|---|
| Claude Code | Keeps `--permission-mode manual`; `claude-settings.json` adds `"Edit"`, `"Write"`, `"NotebookEdit"` to `permissions.deny` | Keeps `Bash(backlot *)` + read-only rules; drops `Bash(git add)` and `Bash(git commit)` | Read-only shell prefixes (such as `git diff --output=...`) are seatbelt, not an OS sandbox; git writes and worktree dirtiness are stopped by `guard` and `deliver` |
| Codex | Keeps `-s workspace-write -a on-request` (so `backlot deliver --report -` / `progress` can write studio ledger files outside the worktree) | None (no allow list) | Codex relies on `-a on-request` plus stage `guard` (refusing git writes) and `deliver` (refusing any dirty worktree or moved `HEAD`); arbitrary file writes outside git still depend on `deliver` |
| Devin | Keeps `--permission-mode smart`; `.devin/config.local.json` adds `"Write(*)"` to `permissions.deny` | Keeps read-only `Exec(...)` allow rules (`smart` handles `backlot` identically to `standard`) | `"Write(*)"` denies Devin's write tool and `smart` prompts on unallowed shell commands; arbitrary shell mutations still depend on `guard` and `deliver` |
| OpenCode | Keeps `--standalone -s <id>`; `OPENCODE_CONFIG_CONTENT` sets `"permission": {"edit": "deny"}` (covers `edit`, `patch`, `write`) | None | Shell commands follow OpenCode defaults; file/git cleanliness at delivery is guaranteed by `guard` and `deliver` |
| cursor-agent | Keeps `--trust --model <m>` (no `--mode plan`); `cli-config.json` sets `"deny": ["Write(*)", "Write(**)"]` | Keeps `Shell(backlot)` + read-only rules; drops `Shell(git add)` and `Shell(git commit)` | Shell writes not matched by `Write(*)`/`Shell(...)` still hit prompts, `guard`, and `deliver` |
| cmd | Keeps default mode + `.commandcode/settings.json` `permissions.deny` adds `"Edit"` and `"Write"` (on top of `mcp__*`) | Keeps `Shell(backlot)` + read-only rules; drops `Shell(git add:*)` and `Shell(git commit:*)` | Deliberately avoids `--permission-mode plan`: `cmd`'s `isPlanSafe` rejects `Shell(backlot)` before allow rules and would block `backlot deliver`. `Edit`/`Write` are denied at Rung 1; shell writes are stopped by `guard` and `deliver` |
| cline | Keeps `-i --yolo` (preserving `forceLocalBackend`); `.cline/hooks/PreToolUse.sh` removes `editor` branch | Keeps `backlot` + read-only rules; drops `git add` and `git commit` from `allowed` | `PreToolUse.sh` cancels `editor` before execution and `guard`/`deliver` stop shell writes; ensure no conflicting shared Cline Hub daemon overrides local env/hooks |
| agy | Keeps `--mode accept-edits`; `.agy-settings.<role>.json` `permissions.deny` adds mutating `command(git ...)` prefixes + `PreToolUse` hook denies file-writing tools | None (`PreToolUse` allows `backlot`) | Native `command(...)` is prefix-matched (`bash -c` hits `PreToolUse` `guard_shell` and `deliver`), and `PreToolUse` (`backlot hook --runner agy`) denies file-write tools whenever hooks are loaded |
| pi | Keeps `--no-extensions -e pi-guard.js --no-mcp`; `roles/<role>/pi-hook.sh` uses `script_readonly` (omits `editor` branch), and `apply_permits` never widens a `readonly` hook | Keeps `backlot` in static `allowed` while dropping `git add`, `git commit`, and declared checks; read-only shell commands have no static prefix list on any profile and instead delegate to `backlot hook pi` | `pi-guard.js` cancels file edits, unknown tools, and `user_bash` before execution while `pi-hook.sh` + `backlot hook pi` gate `bash` and `guard`/`deliver` enforce clean git state |

## Screen patterns

Observed on real runs. These are the first entries for each adapter's pattern table and need captured fixtures.

| Runner | Screen shows | Meaning | Response |
|---|---|---|---|
| Claude Code | `Quick safety check` with `Yes, I trust this folder`, cursor on `❯ No, exit` | First use of a folder that is a git repository | One key per tick from the cursor's line: Down on `No`, Enter on `Yes`, only when the terminal's cwd is the role's own folder |
| Codex | Workspace trust prompt | First run in a folder | Launch-time `-c 'projects={"<cwd>"={trust_level="trusted"}}'` keeps it away; if seen, answer for the actor's own work area only |
| Devin | `Connection error` | Stopped until it gets a message | **Recognized** — the stage raises `connection error` and sends a short `continue` after 15 s, three times, then escalates |
| Devin | `Reached free model rate limit ... reset in N minutes` | Rate limited, status reads `done` | **Recognized** — a `done`/`idle`/`waiting` tail is read; wait the parsed reset, then a short retry. Do not change model |
| cursor-agent | `Workspace Trust Required` with `Trust this workspace` | First launch in an untrusted folder | `--trust` is passed at launch, so the dialog should never appear; if it does it is the user's — the stage never answers it, even for an actor |
| cmd | `Do you trust the files in this folder?` with `❯ 1. Yes, proceed` | First launch in a non-empty untrusted folder | `--trust` is passed at launch, so the dialog should never appear; if it does it is the user's — the stage never answers it, even for an actor |
| cmd | `Tool Permission` (`⚠ Outside the workspace`, `❯ 1. Yes` / `2. No, tell Command Code what to do differently`) or `Create File` (`Do you want to create …?`, `❯ 1. Yes` / `2. Yes, allow all edits this session` / `3. No, tell Command Code what to do differently`) with `↑/↓ navigate · enter select` | Tool/folder/file permission dialog needing approval | **Recognized permission** (`cmd_picker`, never `question`) — actor dialogs route to the director (`needs_user = false`), extracting prompt block & detail (`needs to run` / `Do you want to`); `enter` runs `1.`, `esc` cancels |
| cline | `Cline needs permission` with `Approve tool call?` and `[y] Approve   [n] Deny` | Auto-approve was switched off by hand — `--yolo` forces it on, so the prompt should never appear | The stage presses nothing: `y` and `n` are both a mode it must not change. The attention stays open for the user |
| agy | `Welcome to the Antigravity CLI. You are currently not signed in.` + `Signing in...` (also `status: blocked` / `kind: auth`) | Transient startup login check at launch | Read as `Working`; raises no attention during `DEFAULT_TIMEOUT_MS` (90 s), then raises `auth error` (`needs_user = true`) if still stuck and clears `signed in` once finished |
| agy | Bottom composer box holding non-empty wrapped draft (`> …` between horizontal rules) above/without report prose | Person is already typing a reply at the terminal | `has_bottom_composer` / `has_non_empty_draft` reads `Waiting` (even with `waiting_for_person`); never splits into `question` or cites prose above the rule |
| agy | `Accessing workspace:` with `Do you trust the contents of this project?` and `> Yes, I trust this folder` | First launch (or `--conversation`) in an untrusted folder when `[stage] answer_trust = false` (1.5.16; 1.5.18 skips via `--settings` `trustedWorkspaces` when on) | Stage writes `trustedWorkspaces` at launch when `answer_trust` is on; when off or seen, cursor starts on `Yes` and the stage leaves it for the user |
| agy | `Requesting permission for:` / `Run this command?` with `> 1. Yes, run command` | Command needing approval under `request-review`, `strict` or unsandboxed `proceed-in-sandbox` (1.5.16) | `enter` runs once (`1.`); `esc` cancels (`Interrupted`); `4` (`request-review`) or `2` (`strict`) declines. Escalated under D2 |
| agy | `Question 1/1:` with `> 1.` options and `↑/↓ Navigate · enter Select · esc Skip` | Plan-mode question picker (`--mode plan`, 1.5.16) | `up`/`down` + `enter` selects; `esc` skips. Escalated under D2 |
| pi | Col-0 equal-width `─` borders enclosing `backlot permission: <cmd>`, `Run this shell command?`, `→ Yes` / `No`, and cancel hint (`esc cancel`, `escape/ctrl+c cancel`, or `escape cancel`) | Shell command needing interactive approval (`ctx.ui.confirm` after `backlot hook pi` `ask`; OSC 7501 `blocked`/`permission`) | **Recognized permission** (`work_pi::find_panel`; `episode_ready` gates screen fallback on status `None` or `blocked`/`permission`); `enter` confirms `→ Yes`, `esc` cancels (`Command denied by permission prompt`); cursor shift changes `prompt_block` (`Fresh::Changed`) |
| Any | Permission dialog | Waiting on a person | Approval policy |

Fixtures use neutral data only: `host-a`, `alice`, `/home/user`, `acme-shop`.

## First version

Claude Code, Codex, Devin, OpenCode, cursor-agent, cmd, cline and agy. Kimi and others follow the
same adapter shape when needed.

## Remembered permission rules

When you approve a shell prompt with `--scope role` or `--scope studio`, backlot stores the derived narrow stem and writes active grants beside the fixed read-only rules on every later start and resume:

| runner | remembered shell form |
| --- | --- |
| devin | `Exec(<stem>)` in `<worktree>/.devin/config.local.json` `permissions.allow` |
| cmd | `Shell(<stem>:*)` in `<worktree>/.commandcode/settings.json` `permissions.allow`; bare multi-purpose families are never emitted |
| claude | `Bash(<stem>)` and `Bash(<stem> *)` in the session `--allowedTools` argv |
| cursor | `Shell(<stem>)` in `config/cli-config.json` `permissions.allow` |
| agy | `command(<stem>)` in `<worktree>/.agy-settings.<role>.json` `permissions.allow` |
| pi | No static native allow rule — remembered `PermitKind::Shell` grants stay out of `pi-hook.sh` and are matched dynamically by `backlot hook pi` alongside exact single-line `[[checks]]` (`PermitAutoAllow` + `permit.used`, `0` dialogs) |

Edit grants store one canonical file path inside the role worktree or studio repository. cursor writes the measured exact `Write(<path>)` form and claude writes `Edit(<path>)`; cmd, devin and agy have no exact measured path form in this step, so their edit grants are enforced by backlot's auto-answer rather than a native file rule. Paths containing `..`, secrets such as `.env` or `.ssh`, or paths outside the role/studio roots cannot be remembered.

Direct path permits (`backlot permit grant`) are role-scoped directory grants. `cursor` receives the exact `Write(<path>)` form and `claude` `Edit(<path>)`; `cmd` also receives the directory in `permissions.additionalDirectories` and its `--add-dir` argv; and `cline`'s generated `PreToolUse.sh` as well as non-`readonly` `pi` roles' `roles/<role>/pi-hook.sh` treat absolute paths inside the granted tree like paths inside the worktree (`readonly` `pi` hooks are never widened, and remembered shell grants stay out of `pi`'s static allowlist and are enforced dynamically at pre-tool time by `backlot hook pi`).

Rules carrying runner syntax or glob metacharacters are not written natively; they still exist in the ledger for backlot's own coverage check. Rules for `find`, `fd`, `rg`, `sort`, `tar` and `sed` are ledger-only for every runner: a native prefix rule cannot exclude their later exec- or write-capable flags, while backlot's coverage check inspects the whole argument vector. This also applies to the fixed `rg` read-only coverage: plain `rg` is still covered without a grant, but no runner receives a native `rg` prefix. Guards and deny rules always win over an allow rule.

## Machine guard snapshot sync (`--machine`)

Unlike hub roles (which read the local studio `events.jsonl` synchronously), `--machine` workers enforce policy from `<worker_dir>/guard.json` (`GuardSnapshot`, `GUARD_SNAPSHOT_SCHEMA = 1`, `crates/backlot-model/src/guard_snapshot.rs`) synchronized by `guard_snapshot_sync::sync_guard_snapshot_at` (`crates/backlot-stage/src/guard_snapshot_sync.rs:44-98`):

- **Proactive syncs:** `act.rs:987` forces a write (`force = true`) before `terminal.run` starts a role, and `hcard.rs:177-186` triggers a sync (`force = false`) immediately after processing `CardAction::RemoteAccess`.
- **Periodic background sync lag:** During steady state, when `machine.is_some()`, the stage daemon main loop (`crates/backlot-stage/src/daemon.rs:1055-1067`, polling on `sub_thread::TICK = Duration::from_secs(1)` in `crates/backlot-stage/src/sub_thread.rs:17`) calls `sync_guard_snapshot_at(..., false, now_ms)` once per tick and again whenever `drain_studio` consumes role docs (`n > 0`), issuing RPC `file_write` only when `GuardSnapshot::inputs_eq` (`crates/backlot-model/src/guard_snapshot.rs:249`) changes. Out-of-band studio ledger updates (such as `permit.granted`, `permit.revoked`, or role updates) can therefore take up to one daemon `TICK` (~1 s) plus `file_write` latency before `<worker_dir>/guard.json` reflects them on the remote worker.
