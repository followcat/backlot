# agy usage format probe

## Conclusion

**Yes, with a granularity caveat.** agy 1.5.22 keeps local numeric token records readable by conversation/session id. They are JSON Lines rows of type `PLANNER_RESPONSE`: one row per model/planner step, not one pre-aggregated row per user input. A user-turn total must sum planner rows between `USER_INPUT` step boundaries; no explicit user-turn id or pre-aggregated user-turn usage row was found.

## File kind and session matching

- File kind: newline-delimited JSON (`.jsonl`) transcript log.
- Direct session-id path: `/home/user/.gemini/antigravity-cli/brain/<session-id>/.system_generated/logs/transcript.jsonl`.
- `<session-id>` is the agy conversation id and also the stem of `/home/user/.gemini/antigravity-cli/conversations/<session-id>.db`.
- `/home/user/.gemini/antigravity-cli/cache/last_conversations.json` maps absolute cwd strings to conversation ids. When the session id is already known, the brain path is direct and needs no sqlite read.
- `transcript_full.jsonl` carries the same numeric token rows. The chunk files byte-concatenate to their respective top-level files. Read only compact top-level `transcript.jsonl` for usage; reading full files or chunks as well would double count.

## Redacted field-name listing

Rows selected with `type == "PLANNER_RESPONSE"` carry:

| field | observed type / meaning |
|---|---|
| `type` | string; exact usage-row selector `PLANNER_RESPONSE` |
| `source` | string; observed as `MODEL` |
| `status` | string; observed as `DONE` |
| `step_index` | integer; per-session step ordering |
| `created_at` | ISO-8601 UTC string in `YYYY-MM-DDTHH:MM:SSZ` shape |
| `model` | string; model for that planner step |
| `input_tokens` | integer token bucket |
| `output_tokens` | integer token bucket |
| `cache_read_tokens` | integer token bucket |

Rows can also carry `content`, `thinking`, `tool_calls` and `truncated_fields`; those fields are text/complex payloads and must not be copied into usage metrics. The session id comes from the brain directory name, not a row field.

Not observed in transcript rows: a turn id, `total_tokens`, `cache_write_tokens`, `thinking_output_tokens` or `response_output_tokens`. `CHECKPOINT` rows carry token-looking fields but no `model`, and their numbers did not match adjacent or cumulative planner rows in the inspected data. Do not count checkpoints as model usage; filter exactly `type == "PLANNER_RESPONSE"`.

Treat `input_tokens`, `output_tokens` and `cache_read_tokens` as separate buckets. `input_tokens` is not a total prompt-token count.

## Verification summary

Read-only local probes only; no hc sessions were touched. In the inspected local snapshot, every conversation-db stem had a same-named brain directory and transcript log. Every inspected planner row had integer `input_tokens`, `output_tokens` and `cache_read_tokens`, an integer `step_index`, and a parseable `created_at`. A multi-session comparison found identical numeric token rows in `transcript.jsonl` and `transcript_full.jsonl`; chunk series byte-concatenated to their top-level files. Most `USER_INPUT` groups contained multiple planner rows, establishing the granularity caveat.
