# Studio metrics and digest

`backlot metrics` and `backlot digest` read studio ledgers and Hollywood's ledger without spawning
any agent, mutating state, or calling models. Unrecognized `unknown` events are skipped and counted
in `unknown_events` / `unknown_events_skipped` so newer ledgers stay readable.

## Commands

```sh
backlot metrics --all
backlot metrics --studio acme-shop --since 7d --json
backlot digest --studio acme-shop --since 24h
backlot digest --all --format json
backlot scorecard --studio acme-shop
backlot scorecard --studio acme-shop --json
```

- `--studio <id>` and `--all` are mutually exclusive; omitting both covers every active studio.
- `--since <dur>` accepts `ms`, `s`, `m`, `h`, `d`, `w` and compound spans (`1d12h`).
  - `backlot metrics` defaults to full history; `--since <dur>` keeps events with `ts_ms >= now_ms - dur`.
  - `backlot digest` defaults to `--since 24h` and `--format md`.
- `backlot metrics` renders tables `<= 100` columns wide; `--json` prints the structured document.
- `backlot digest --format md` prints per-studio activity, pending human items, rate limits, and
  the requirement coverage matrix. `--format json` emits the matching JSON document.

## Metric definitions

All ratios return `null` in JSON (and `-` in tables) when their denominator or sample count is 0.
`all` pools raw samples across selected studios rather than averaging per-studio medians or rates.

- **Quality**
  - `delivered_tasks`: tasks with at least one `task.delivered` (whose first delivery falls in `--since`).
  - `first_delivery_accepted`: subset whose first delivery received `task.reviewed` with `verdict = accepted`.
  - `first_delivery_pass_rate`: `first_delivery_accepted / delivered_tasks`.
  - `deliveries`: `task.delivered` events in window.
  - `changes_requested_reviews`: `task.reviewed` events in window with `verdict = changes_requested`.
  - `changes_requested_rate`: `changes_requested_reviews / deliveries`.
  - `early_tasks`: `task.created` events in window recorded with `seq` earlier than the first `dispatch` message (`purpose = "dispatch"`) of that `requirement_version` (when a dispatch exists for that version).
- **Supervision (AD-2, `supervision`)**
  - `delivered_tasks`: same denominator as quality — tasks whose first delivery falls in the window.
  - `director_first_pass_accepted` / `director_first_pass_rate`: today's director-only first pass, the same numbers as quality's `first_delivery_accepted` / `first_delivery_pass_rate` under an explicit name.
  - `first_pass_accepted` / `first_pass_rate`: the AD-2 first pass — delivery 1 was `accepted` by the director **and** no supervision `changes_requested` on delivery 1 stands. An overruled dispute does not count against it.
  - `send_back_tasks` / `send_back_rate`: delivery 1 received a supervision `changes_requested` that still stands.
  - `overruled_disputes`: delivery-1 supervision `changes_requested` verdicts later overruled by a dispute.
  - `skipped`: `supervision.skipped` events in the window.
  - Every rate has its raw counts beside it (D8); rework stays `Task::rework_rounds`, the task's total across casts, so a re-cast after a send-back never resets it.
- **Design (S0c, `design`)**
  - `signed_designs`: signed opening designs in the window (the current one plus retained history).
  - `rounds_to_sign_total` / `rounds_to_sign_max` / `rounds_to_sign_mean`: the round number a signed design reached, summed, maxed and averaged across signed designs.
  - `person_inputs` / `person_inputs_per_round`: `user_input` design entries whose source is `tell` or `hook` (a producer relay note is not a person input), and the same count per design round.
  - `superseded_ads`: ADs a `decision` message supersedes after the first sign-off and inside the window. The ledger records the relation only in the message body, so `metrics` parses it from `messages/` and no event is emitted.
  - `halts_after_sign`, `req_version_after_sign`, `revisions_after_sign`: `studio.halted`, `req.version` and `design.entry` events with `seq` after the **earliest** `design.signed`, in the window. Using the earliest sign means a later sign never erases escapes that already happened after an earlier one.
  - Unknown `cause` or `slot` values from a newer ledger replay as `Cause::Unknown` / `DesignSlot::Unknown` (AD-5 reader-first) instead of failing the line. Tolerance is read-only: a review, finding or verdict that would write an unknown cause is refused (`validate` and the `--findings` load), symmetric with an unknown design slot, so the ledger never gains a value it does not define.
- **Checks and coverage**
  - `configured`: `true` when `studio.created` declared non-empty `checks`. In `all`, `studios_with_checks / studios_total` is reported as `checks_coverage_rate`.
  - `task_checked`, `task_checked_passed`, `task_checked_failed`: `task.checked` runs in window (`passed = exit_code == 0 && !timed_out`).
- **Findings**
  - `task_finding_events`, `findings`: `task.finding` event count and total defect items in window.
- **Continuity**
  - `director_actor_tells`: `message.queued` in window with `from = "director"`, recipient an actor (`actor-<task>-c<n>`), `purpose = null`, and `source_seq = null`.
  - `tells_per_task`: `director_actor_tells / created_tasks`.
- **Attention and guards**
  - `by_class` (`needs_you`, `stuck`, `info`): `attention.raised` events in window grouped via `AttentionClass::of(reason, needs_user)`, reporting `count`, currently `open` count, and total `open_ms`. Open raises bound at `min(now_ms, finished_ts_ms)` if the studio is finished, or `now_ms`.
  - `needs_user_count`: raises in window with `needs_user = true`.
  - `permission_prompts_not_needs_user`: `permission prompt` raises in window with `needs_user = false` (`count` and `open_ms`).
  - `rate_limited`: `reason = "rate limited"` raises in window clustered per `(role, reset_window)` where matching `reset_at_ms` within 60s belong to one window; reports `total`, `windows`, `max_per_window`, and `avg_per_window`.
  - `approvals`: `role.approval` decisions (`total`, `allow`, `deny`).
  - `refused`: `role.refused` events (`total`, `without_probes`, `probes_dropped_by_209`, and per-rule counts) separating benign read-only git probes (`git --version`, `git rev-parse --show-toplevel`, including `-C <path>` prefixes).
- **Hollywood**
  - `notices_sent`, `notices_dropped`, `drop_rate`: Stage-to-Hollywood messages (`from = "stage"`, `to = "hollywood"`) in Hollywood's ledger filtered to selected studios (plus any unscoped stage notices when `--all`).
- **Timing**
  - `opening_ms` (`opening_p50_ms` across studios): first `req.version` to first `dispatch` message.
  - `review_latency_p50_ms` / `p90_ms`: linear-interpolated percentiles over `reviewed.ts_ms - delivered.ts_ms`.
  - `task_wall_clock_p50_ms`: `closed_ts_ms - first_cast.ts_ms` on `accepted` tasks.
  - `pause_clusters` / `paused_tasks_in_clusters`: maximal runs of `>= 2` consecutive `task.state=paused` events (ignoring `unknown` events).
- **Halts**
  - `halts`: `studio.halted` events in `[since_ms, ..]`.
  - `resumes`: `studio.resumed` events in `[since_ms, ..]`.
  - `false_positives`: `studio.resumed` events in window with `false_positive = true`.
  - `false_positive_share`: `false_positives / resumes` (`null` in JSON and `-` in tables when `resumes = 0`).
  - `halted_ms`: total halted duration across `[since_ms, ..]`, bounding open halts at `min(now_ms, finished_ts_ms)` if finished, or `now_ms`.
- **Parking**
  - `parked_ms`: time the studio carried an active parked mark in the window, clipped at the window and finish time.
  - `park_wakes`: producer/director starts or resumes that happened while the studio was still parked (a wake-on-message; the ordinary restart after `studio.unparked` does not count).
- **Calls (`calls`)**
  - Reads every hub studio's `<studio>/roles/<role>/signals.jsonl` whole, streaming line by line within `[since_ms, ..]` (not the 16 KB `signals::tail` window).
  - **Tool calls (`tool_calls`)**: lines with `event = "PreToolUse"` (or `"beforeShellExecution"` on cursor). `PermitAutoAllow` is ignored.
  - **Turns (`turns`)**: lines with `event = "UserPromptSubmit"`. `Stop` is ignored (`agy` writes two per turn). agy fires `PreInvocation` (recorded as `UserPromptSubmit`) before every model call and restarts its `invocationNum` at 0 for each message, so its lines carry `invocation` and only `invocation = 0` counts as a turn; agy lines written before backlot recorded `invocation` still count once per model call.
  - **Buckets**: `total`, `build_actor`, `audit_actor` (tasks where `is_readonly_or_audit()` holds), `producer`, `director`, `writer`, and `supervisor`.
  - **`build_actor_per_accepted_task`**: `samples`, `p50`, `p90`, and `max` tool calls across build tasks accepted in the window, summing all casts (`actor-<task>-c<n>`) per task (`all` pools per-task samples across available hub studios).
  - **Remote machine studios**: `roles/` lives on the worker machine, so `calls` is `null` in JSON and `n/a` in tables (never `0`). `all.calls` also tracks `studios_available` and `studios_unavailable`.
  - **Hollywood (`all.calls.hollywood`)**: populated from `<base>/hollywood/roles/hollywood/signals.jsonl` in the core-wide / `--all` view (`hollywood_include_unscoped = true`), omitted when `--studio <id>` scopes to one studio.
- **Tokens (`tokens`)**
  - At a runner `Stop`/`StopFailure` hook, the stage reads numeric usage from the runner's own session file and appends one idempotent line to `<studio>/roles/<role>/usage.jsonl`: `ts_ms`, `session`, `model`, `input_tokens`, `output_tokens`, `cache_read_tokens`, and optional `cache_write_tokens`. The file is observational only; nothing is written to the ledger.
  - Devin reads `<home>/.local/share/devin/cli/transcripts/<session>.json`; Command Code reads `<home>/.commandcode/projects/<slug(cwd)>/<session>.jsonl`. agy reads only `<home>/.gemini/antigravity-cli/brain/<session>/.system_generated/logs/transcript.jsonl`: its user-turn total sums `PLANNER_RESPONSE` rows after the latest `USER_INPUT` step (never `CHECKPOINT` rows, and a `CANCELED` planner response still counts), requires integer `step_index`/`input_tokens`/`output_tokens`/`cache_read_tokens`, a parseable `created_at` and a non-empty `model`, and keeps `input_tokens` as uncached input without subtracting cache reads. A turn that mixes models is unavailable rather than priced as one model, and agy has no cache-write bucket so `cache_write_tokens` is `null`. Because agy emits a `PostInvocation` and a `Stop` for one turn, its record's `ts_ms` is the turn's first planner-row `created_at`, so both signals dedupe to one record; a later, more complete read of that turn replaces the partial record instead of appending another. Claude and Codex reuse the transcript readers' session-file discovery and read their numeric usage records. Devin's first `--prompt-file` turn has a `system` step rather than a user step, so its first turn starts at the transcript beginning; after a user follow-up, turns slice after the last real user step, avoiding double-counting. Claude JSONL rows are deduplicated by response `message.id` (falling back to `requestId`), keeping the final streaming row, and synthetic `isMeta`/`isCompactSummary` user rows are not turn boundaries. Counts are normalized billing buckets: `input_tokens` excludes separately reported cache reads/writes where the runner includes them in its input count. A runner with no separate cache-write field reports `cache_write_tokens: null` rather than `0` because those tokens are not separately visible (they remain in ordinary input when the runner folds them in).
  - A transcript with no current-turn usage rows, missing input/output numbers, incomplete cache fields, or malformed/truncated JSONL writes no record and can be retried while the same stop is newest. A trailing `idle_prompt` notification does not hide that stop. Only numeric counters plus `session` and `model` are extracted — never transcript text, prompts, paths, tool input, or tool output. Unsupported or unreadable runners produce no record, so their token fields are `null` in JSON (`null` in tables), never fabricated as `0`.
  - `tokens.roles` is the literal per-role breakdown. The same rows are folded into `total`, `build_actor`, `audit_actor`, `producer`, `director`, `writer`, and `supervisor`; `turns` counts usage records, `roles_reporting` roles with readable usage, and `roles_missing` active roles with no readable usage. Activity means any parseable hook event in the window, not only `UserPromptSubmit`, plus ledger lifecycle/role-written activity such as `RoleStarted`/`RoleResumed`; this keeps cmd/codex Stop-only and hookless unsupported runners visible. `total_tokens` sums the ordinary-input, output, cache-read, and separately reported cache-write billing buckets.
  - Optional prices come from user config `[prices."<runner>/<model>"]` with `input`, `output`, and `cache` numbers in USD per million tokens; optional `cache_write` overrides the write price and otherwise falls back to `cache`. A nonzero cache bucket is not silently zero-priced: if its cache price is absent, cost is `null`. `cost_micros_usd` is USD × 1_000_000 and is non-null only when every contributing turn is priced and no expected role in that bucket is missing; `unpriced_turns` and `roles_missing` say why it is `null`.
  - A remote machine studio's role files live on the worker, so `tokens` is `null` there (`n/a` in tables), exactly like `calls`.

## Capability scorecard

`backlot scorecard [--studio <id>] [--json]` reduces **one** studio's ledger to the measures that say how
well it worked. It is read-only and needs no agent. `studio finish` writes the same document into the studio
directory as `scorecard.json` and `scorecard.md`; both stay in the archive, and the finish output names them.
A finish never depends on it: a compute error is logged and the finish goes on.

- **First pass and rework**
  - `delivered_tasks`: tasks with at least one `task.delivered`.
  - `first_delivery_accepted`: delivered tasks whose first delivery got `task.reviewed` with `verdict = accepted`.
  - `first_pass_accept_rate`: `first_delivery_accepted / delivered_tasks`. This key keeps its value: it is the
    director-only rate, and the same number is also reported beside it as `director_first_pass_rate` (AD-1, no
    measured quantity silently redefined). The AD-2 rate is the separate `first_pass_rate`.
  - `director_first_pass_rate`: today's director-only rate under its explicit name (AD-2).
  - `first_pass_accepted` / `first_pass_rate`: the AD-2 first pass — delivery 1 `accepted` by the director with no
    standing supervision `changes_requested` on delivery 1. An overruled dispute does not count against it.
  - `send_back_tasks` / `send_back_rate`: delivery 1 received a supervision `changes_requested` that still stands.
  - `supervision_skipped`: `supervision.skipped` events. `overruled_disputes`: delivery-1 send-backs later overruled.
  - `rework_rounds_mean` / `rework_rounds_max`: each delivered task's `changes_requested` count
    (`task.rework_rounds`, the task's total **across casts**, so a re-cast after a send-back never resets it),
    averaged and maxed. `null` when nothing was delivered.
- **Person interventions**
  - `asks_to_user`: `tell user --ask` messages (`purpose = "ask"`, `to = "user"`).
  - `person_approvals`: `role.approval` events whose `by.role` is `user`.
  - `takeovers`: `task.state` events with `state = taken_over` (director or person).
  - `person_only_commands`: ledger events recorded by `user` in the in-work person-authority set — `studio.cast`
    (a cast change, including `studio check add|remove`), `studio.kind`, `studio.reopened`, `role.recast`,
    `permit.revoked`, `design.signed`, `ask.acknowledged`. Studio creation and finish are lifecycle bookends and
    are not counted.
- **Time to first evidence**
  - `dispatch_to_first_delivery_p50_ms`: per task, the first `dispatch` message of its `requirement_version` to
    that task's first `task.delivered`; the median across tasks.
  - `dispatch_to_first_passing_check_p50_ms`: the same dispatch to the earliest `task.checked` that passed; the
    median. `null` with no sample.
- **Refusals and prompts**
  - `guard_refusals`: `role.refused` events, probes included (`metrics` carries the probe split).
  - `permission_prompts`: `attention.raised` events with reason `permission prompt`.
  - False `needs you` is not inferable from the ledger, so it is left out rather than guessed.
- **Cost**
  - `deliveries_with_usage`: deliveries carrying a `usage` record.
  - `input_tokens`, `output_tokens`, `total_tokens`: sums over those deliveries.
  - `cost_micros_usd`: the summed cost (USD × 1_000_000); `null` when no delivery has usage.
  - `accepted_tasks`: tasks whose final status is `accepted`.
  - `tokens_per_accepted_task`, `cost_micros_per_accepted_task`: the totals over `accepted_tasks`; `null` when
    there is no usage or no accepted task. The table shows `-` when there is no usage.
- **Defects after accept**
  - `findings_after_accept`: finding items in a `task.finding` naming a delivery that had an `accepted` review.
  - `reopened_tasks`: tasks with a `task.delivered` recorded after their first `accepted` review.

Unrecognized `unknown` events are skipped and counted (`unknown_events_skipped`), as `metrics` does. Every
ratio is `null` in JSON (and `-` in the table) when its denominator or sample count is 0; the table stays within
100 columns, and `--json` is a stable document (`schema_version = 1`).

## Digest and coverage matrix

`backlot digest` summarizes each studio across `[now_ms - since, now_ms]`:

- **Finished**, **Delivered**, **Sent back (`changes_requested`)**, **Blocked**, **Waiting on person** (open `NeedsYou` attentions, unanswered `tell user` asks, waiting design gate), and **Rate limits** (open rate-limit attentions plus window cluster counts).
- **Coverage matrix**: maps `design section -> task -> commits -> task.checked -> verdict`.
  - Citations matching `design v<N> §<id>` in a task's `acceptance` file inside the studio directory produce one row per `(section, task)`; tasks without citations produce one unsectioned row.
  - Studios without configured checks display `checks: none` cleanly and do not error.

## JSON schema (`schema_version = 1`)

- `backlot metrics --json`: `{ schema_version, since_ms, now_ms, unknown_events_skipped, studios: [StudioMetrics...], all: AggregateMetrics }`.
- `backlot digest --format json`: `{ schema_version, since_ms, now_ms, unknown_events_skipped, studios: [StudioDigest...] }`.
