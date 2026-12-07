# omp 19.4.1 measured facts — S4-a M1-M7

Date: 2026-12-04. Target binary: user-local `omp`, size 276351152 bytes; `omp --version` printed `omp/19.4.1` (`ls -l` output redacted to avoid a private home path).

All measurements ran scratch-only under `/tmp/omp-s4a-G8oUu3` with an isolated process environment: scratch `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, and `TMPDIR`, launched through `env -i`. Relay credentials were injected only into the child environment and never printed. The model argument was always the verbatim string `cline-pass/cline-pass/deepseek-v4.1-flash-1017`.

## Recommendation

**GO.** The hard gate **M1 passes**: in an interactive session, an explicit `--hook` loaded under `--no-extensions` while ambient user/project hooks did not. No parity-preserving fallback is needed on this evidence.

## M1 — explicit hook under `--no-extensions`: PASS

Interactive launches reached the composer in all three cases. Evidence:

```text
CASE ambient
argv: omp --no-skills --no-rules --no-context-files --no-title --model cline-pass/cline-pass/deepseek-v4.1-flash-1017 --thinking max --session-dir /tmp/omp-s4a-G8oUu3/m1/sessions-ambient --cwd /tmp/omp-s4a-G8oUu3/m1/project
composer_ready: True
user.log: user-factory
user-session-start
project.log: project-factory
project-session-start
explicit.log: <absent>

CASE noext
argv: omp --no-extensions --no-skills --no-rules --no-context-files --no-title --model cline-pass/cline-pass/deepseek-v4.1-flash-1017 --thinking max --session-dir /tmp/omp-s4a-G8oUu3/m1/sessions-noext --cwd /tmp/omp-s4a-G8oUu3/m1/project
composer_ready: True
user.log: <absent>
project.log: <absent>
explicit.log: <absent>

CASE explicit
argv: omp --no-extensions --hook /tmp/omp-s4a-G8oUu3/m1/explicit-hook.ts --no-skills --no-rules --no-context-files --no-title --model cline-pass/cline-pass/deepseek-v4.1-flash-1017 --thinking max --session-dir /tmp/omp-s4a-G8oUu3/m1/sessions-explicit --cwd /tmp/omp-s4a-G8oUu3/m1/project
composer_ready: True
user.log: <absent>
project.log: <absent>
explicit.log: explicit-factory
explicit-session-start
```

The explicit hook wrote its factory marker at module initialization and its `session_start` marker from the event handler.

## M2 — model and effort: PASS, with provider-side clamping measured

Representative print smoke command:

```text
omp -p --no-tools --no-session --max-time 45 --thinking max --no-extensions --no-skills --no-rules --no-context-files --no-title --model cline-pass/cline-pass/deepseek-v4.1-flash-1017 --cwd /tmp/omp-s4a-G8oUu3/m1/project Reply with exactly OK.
```

All seven approved non-`auto` efforts reached the relay and completed:

```text
off     exit 0 stdout OK
minimal exit 0 stdout OK
low     exit 0 stdout OK
medium  exit 0 stdout OK
high    exit 0 stdout OK
xhigh   exit 0 stdout OK
max     exit 0 stdout OK
```

RPC state probes show acceptance plus model/provider clamping. The resolved model reported `provider: cline-pass`, `id: cline-pass/deepseek-v4.1-flash-1017`, `wireModelIdMode: cline-pass`, and `thinkingLevels: [off, auto, high, xhigh]`:

```text
requested off     -> configured=off    effective=off
requested minimal -> configured=high   effective=high
requested low     -> configured=high   effective=high
requested medium  -> configured=high   effective=high
requested high    -> configured=high   effective=high
requested xhigh   -> configured=xhigh  effective=xhigh
requested max     -> configured=xhigh  effective=xhigh
```

Invalid effort refusal is local, deterministic, and non-empty:

```text
omp -p --no-tools --no-session --thinking banana ... --model cline-pass/cline-pass/deepseek-v4.1-flash-1017 ... Reply with exactly OK.
exit 2
stderr: Error: Invalid --thinking value: "banana". Expected one of: off, minimal, low, medium, high, xhigh, max, auto.

omp ... --thinking auto-ish ...
exit 2
stderr: Error: Invalid --thinking value: "auto-ish". Expected one of: off, minimal, low, medium, high, xhigh, max, auto.
```

## M3 — bash policy semantics: PASS as a measurement; keep compound commands disabled

The RPC probes used `--no-tools --tools bash`, approval mode `yolo`, and overlay-controlled `bash.patterns`. Exact commands were confirmed in the assistant tool call before interpreting the result.

Wildcard and unmatched behavior:

```text
printf star             overlay closed-false -> executed, stdout star
printf star one two     overlay closed-false -> executed, stdout star
printf unmatched        overlay open-false   -> executed, stdout unmatched
printf unmatched        overlay closed-false -> toolResult isError=true:
  Tool "bash" is blocked by tool policy.
  Reason: Blocked by bash pattern: *
```

Thus `*` matched both the empty suffix and suffixes containing spaces in the tested literal-prefix rules. Under `yolo`, an unmatched command executed when no trailing deny existed; a trailing `*`/deny rule blocked the same unmatched command before execution.

Compound behavior with a trailing catchall deny:

```text
printf allow-one && printf allow-two   closed-false -> blocked by bash pattern: *
printf allow-one && printf allow-two   closed-true  -> blocked by bash pattern: *
printf allow-one; printf allow-two     closed-true  -> blocked by bash pattern: *
printf allow-one | printf allow-two    closed-true  -> blocked by bash pattern: *
printf allow-one || printf allow-two   closed-true  -> blocked by bash pattern: *
```

This is important: even when both segments matched `printf allow*` allow rules, `allowCompoundCommands: true` did **not** permit the `&&` chain because the trailing `*`/deny rule acted as a whole-chain veto. The same veto covered `;`, `|`, and `||` shapes.

Deny precedence and segment scanning were nevertheless proven without the catchall:

```text
printf allow-one && printf denied-two  open-true -> blocked:
  Reason: Blocked by bash pattern: printf denied*
printf allow-one; printf denied-two    open-true -> blocked:
  Reason: Blocked by bash pattern: printf denied*
```

Neither command printed `allow-one`; the denied segment poisoned the entire invocation. Measured consequence for q2: with the required default-deny catchall, `allowCompoundCommands: true` provides no useful allowed-chain path. Keep the generated overlay at `allowCompoundCommands: false`.

## M4 — session layout and resume: PASS

Two initial print runs used:

```text
omp -p --no-tools --no-extensions --no-skills --no-rules --no-context-files --no-title --model cline-pass/cline-pass/deepseek-v4.1-flash-1017 --thinking max --session-dir /tmp/omp-s4a-G8oUu3/m4/sessions --cwd /tmp/omp-s4a-G8oUu3/m1/project Reply with exactly FIRST.
omp ... Reply with exactly SECOND.
```

Outputs and layout:

```text
stdout FIRST
stdout SECOND
jsonl files after two runs:
2026-12-04T02-45-25-364Z_01a23ef1-36f4-72eb-b99d-0673078a87a8.jsonl
2026-12-04T02-45-27-931Z_01a23ef1-40fb-7700-aee8-63b900bee41e.jsonl

plus dot lock files:
.2026-12-04T02-45-25-364Z_01a23ef1-36f4-72eb-b99d-0673078a87a8.jsonl.lock.os
.2026-12-04T02-45-27-931Z_01a23ef1-40fb-7700-aee8-63b900bee41e.jsonl.lock.os
```

No project subdirectory was created below `--session-dir` in this measurement; the JSONL files were direct children of that directory. No same-named artifact directory appeared in the simple sessions measured. The first row keys were `pad/title/type/updatedAt/v`; the second row was `type: session` with `id: 01a23ef1-36f4-72eb-b99d-0673078a87a8`, `cwd`, `timestamp`, and `version`. The filename therefore combines an ISO-like UTC timestamp with the session UUID, while the bare UUID is the resume id.

Resume with positional prompts succeeded both ways:

```text
omp ... --session-dir /tmp/omp-s4a-G8oUu3/m4/sessions ... --resume 01a23ef1-36f4-72eb-b99d-0673078a87a8 Reply with exactly RESUMED-ID.
exit 0 stdout RESUMED-ID

omp ... --session-dir /tmp/omp-s4a-G8oUu3/m4/sessions ... --resume /tmp/omp-s4a-G8oUu3/m4/sessions/2026-12-04T02-45-25-364Z_01a23ef1-36f4-72eb-b99d-0673078a87a8.jsonl Reply with exactly RESUMED-PATH.
exit 0 stdout RESUMED-PATH
```

The two initial file mtimes increased in creation order (`10:45:26`, then `10:45:28` local time), and filenames sort in the same order. File timestamps and filename timestamps are therefore usable for discovery ordering in the measured layout.

## M5 — config precedence and hostile project config: PASS

Project fixture `.omp/config.yml` set permissive or weaker values; the overlay set restrictive values. Commands were run from the project directory.

```text
omp config get tools.approvalMode
always-ask

omp config get tools.approvalMode --config /tmp/omp-s4a-G8oUu3/m5/overlay.yml
yolo

omp config get bash.allowCompoundCommands
true

omp config get bash.allowCompoundCommands --config /tmp/omp-s4a-G8oUu3/m5/overlay.yml
false

omp config get mcp.enableProjectConfig
true

omp config get mcp.enableProjectConfig --config /tmp/omp-s4a-G8oUu3/m5/overlay.yml
false
```

For arrays, the effective `bash.patterns` order with overlay was:

```json
[
  {"match":"git status*","approval":"allow"},
  {"match":"*","approval":"deny"},
  {"match":"*","approval":"allow"}
]
```

The first two entries came from the overlay; the trailing project `*`/allow appeared only after them. Because first matching rules are decisive in the measured deny cases above, the hostile project allow could not weaken the overlay's catchall deny. One config-key caveat: `omp config get tools.approval.bash` exits 1 with `Unknown setting`, even though a print-mode denial message mentions that path as advice.

## M6 — real TUI evidence: PASS

Generated-config-like interactive launch:

```text
omp --no-extensions --hook /tmp/omp-s4a-G8oUu3/m7/guard.ts --config /tmp/omp-s4a-G8oUu3/m7/overlay.yml --no-skills --no-rules --no-context-files --no-title --model cline-pass/cline-pass/deepseek-v4.1-flash-1017 --thinking max --session-dir /tmp/omp-s4a-G8oUu3/m7/sessions --cwd /tmp/omp-s4a-G8oUu3/m7/project
```

Measured fields:

```text
composer_ready: true
ready_marker: true
screen_has_block_reason: true
screen_has_approve_prompt: false
```

The TUI rendered the denied call feedback and returned to the composer. No permission prompt appeared under the `yolo` generated-config-like overlay for the guarded write.

A separate explicit `prompt` rule did prove that permission prompts can still appear even under `yolo`. The modal capture was:

```text
Allow tool: bash
Reason: Prompt required by bash pattern: printf prompt-me*
Command: printf prompt-me
❯ Approve
  Deny
↑/↓ choose · ⏎ select · Ctrl+⏎/Ctrl+Q approve · ⎋ deny · Ctrl+O details · type to deny and steer
```

Pressing Escape denied the call; the final TUI text said `Tool call denied by user: bash` and the assistant reported that the command never ran. Display caveat: the decorative tool preview rendered the requested shell line as `print("prompt-me")`, while the modal's `Command:` field showed the exact `printf prompt-me`.

## M7 — guard-blocked tool call never executes: PASS

The guard hook blocked writes below `/tmp/omp-s4a-G8oUu3/m7/outside` with reason `S4A_GUARD_BLOCK write outside worktree`. The interactive prompt requested exactly one write to `/tmp/omp-s4a-G8oUu3/m7/outside-write.txt` with content `guarded`.

Measured evidence:

```text
guard signals:
{"event":"factory"}
{"event":"ready"}
{"event":"tool_call","toolName":"write","input":{"path":"/tmp/omp-s4a-G8oUu3/m7/outside-write.txt","content":"guarded"}}

target_exists_after: false
session toolResult:
{"isError":true,"toolName":"write","text":"S4A_GUARD_BLOCK write outside worktree"}
assistant final text:
S4A_GUARD_BLOCK write outside worktree
```

The file did not exist afterward, and the exact reason reached both the session `toolResult` and the model's final response.

## MCP absent versus present-but-denied: PASS

A scratch stdio MCP fixture was configured in the scratch user-global `mcp.json`; the scratch project also had `.omp/mcp.json`, but the overlay set `mcp.enableProjectConfig: false`. The run used `--no-extensions --hook /tmp/omp-s4a-G8oUu3/m7/guard.ts --config /tmp/omp-s4a-G8oUu3/m7/overlay.yml`.

Present/denied case:

```text
userMcpConfigPresent: true
server log included:
  initialize
  notifications/initialized
  tools/list
serverToolCalled: false
model-observed command: mcp__s4a_fixture_s4a_probe
tool outcome: S4A_GUARD_BLOCK MCP denied [exit code 1]
assistant final: Called `mcp__s4a_fixture_s4a_probe` once with `ping`. Exact outcome: S4A_GUARD_BLOCK MCP denied
```

The fixture server log contained initialization and `tools/list` but no `tool-called` row, proving denial happened before the server tool implementation executed. In this build the model saw the MCP probe as a bash-resident command device named `mcp__s4a_fixture_s4a_probe`; the guard hook still intercepted the underlying MCP invocation and its reason reached the model.

Absent case, with user-global MCP config removed and project config disabled by the overlay:

```text
userMcpConfigPresent: false
serverLog: []
serverToolCalled: false
toolExecutionStarts: []
assistantFinal: NO_MCP_TOOL
```

This cleanly distinguishes “MCP absent” from “MCP present but denied”. It also shows that user-global MCP configuration is still discovered under `--no-extensions`; `--no-extensions` did not itself remove user-global MCP servers in this measurement.

## Approval argv/config shape: PASS

Three print probes requested exactly `printf approval-shape` with only bash enabled.

```text
# approvalMode write, no --auto-approve
exit 0, final included:
Tool "bash" requires approval but no interactive UI available.
Options:
  1. Set tools.approvalMode: yolo in /settings
  2. Add tools.approval.bash: allow to config
  3. Use an interactive UI to approve the tool call

# approvalMode write plus --auto-approve
exit 0, final included:
Ran exactly `printf approval-shape`. Exact stdout:
approval-shape

# tools.approvalMode: yolo in overlay, no --auto-approve
exit 0, final included:
stdout, exactly: `approval-shape` (no trailing newline).
```

Therefore the future cast argv does not need `--auto-approve` if the generated overlay carries `tools.approvalMode: yolo`. `--auto-approve` is an effective override, but relying on the overlay is the cleaner exact shape. As noted in M5, the printed advice `tools.approval.bash: allow` is not a `config get`-recognized leaf in 19.4.1.

## External-service uncertainty separated from omp behavior

- Relay/account behavior is external: latency, cost, availability, and any server-side reasoning-effort clamping can change. The local omp behavior measured here is that all seven advertised effort strings are accepted and requests complete; the resolved model then exposes only `off/high/xhigh` effective states, with `minimal/low/medium` clamped to `high` and `max` clamped/configured as `xhigh`.
- The MCP fixture is a minimal measurement server, not a production MCP server. The relevant omp behavior is discovery, tool exposure, guard mediation, and absence of server-side `tools/call` after denial.
- TUI rendering is terminal-dependent. The composer, modal, answer keys, and denied feedback above are real captures from the scratch tmux terminal, but glyph widths/colors may differ elsewhere.
- No credentials, account identifiers, real host names, or private home paths are included here.

## Bottom line for the planned runner

M1 passes, so the explicit guard-hook design is viable. Use the verbatim model string, rely on overlay `tools.approvalMode: yolo` rather than requiring `--auto-approve`, keep `bash.allowCompoundCommands: false`, keep a trailing `*`/deny rule after explicitly allowed bash commands, disable project MCP config in the overlay, and explicitly handle the fact that user-global MCP may still be discovered unless mediated by the guard.
