# Changelog

All notable changes to backlot are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

backlot is a fork of [hc-tui](https://github.com/followcat/hc-tui). This file
records backlot's own releases; for the hc-tui releases selectively merged in
(up to v0.1.32), see [hc-tui's changelog](https://github.com/followcat/hc-tui/blob/main/CHANGELOG.md).

## Unreleased

## 0.6.66 — 2026-12-15

### Added

- **Immutable studio artifact store & ephemeral-path acceptance lint**: `backlot artifact freeze|list|path|verify` freezes inputs and evidence into `<studio>/artifacts/` (`0444`, SHA-256 verified, `artifact.frozen`), and `task new` / `plan publish --kind acceptance` reject volatile paths (`work/t<N>/...`, `/tmp/...`, `roles/<role>/{scratch,tmp}/...`, `$ROLE_SCRATCH_DIR/...`) up front.
- **Evidence no-delete guard & delivery persistence gate**: studio `protected_paths` (`studio.policy`) and per-task `--protect-path` / `--evidence-policy none|vcs|artifact` (`task.policy`, `delivery.evidence`) block destructive shell, git, and editor overwrites/deletes across `<studio>/artifacts/` and protected paths while keeping reads, appends, and new files allowed; `backlot deliver --evidence <path>...` verifies VCS tree membership or auto-freezes evidence artifacts.
- **`HEAD`-pinned offline preflight & requirement-level evidence budget**: `backlot evidence check|record|status`, `backlot ask --run --evidence`, `evidence_budget_per_req`, and automatic `HEAD`-pinned `evidence.preflight_passed` recording on clean `backlot check-run <preflight>` runs; reaching the budget raises `evidence budget exhausted` (`needs you`) and blocks further live evidence runs until `req.version` advances.
- **Counted shell permits & fix-gated retry**: `backlot approve` and `backlot permit grant --shell` accept `--uses <N>`, `--retry-after-fix` (with `--uses 2` on role shell permits), and `--evidence` (`permit.constraints`). Attempt 2 mechanically requires an attempt-1 `harness_fault` record, a newer clean git `HEAD`, and a fresh preflight pass on that `HEAD`; counted/gated permits never leak into static runner allowlists.

### Fixed

- **Guard permission-prompt noise & refusal guidance**: auto-allow `uv run --with <spec>` pins declared in `[[checks]]` across pi and non-pi hooks, strip benign read-only env prefixes (`GIT_OPTIONAL_LOCKS=0`, `PYTHONDONTWRITEBYTECODE=1`, etc.), allow verified studio role protocol commands (`backlot_role_protocol_verb`, `design show`) with strict redirection/cross-studio hardening, and include `git show`/`git diff`/`git log` guidance on `git path outside work area` refusals.

## 0.6.65 — 2026-12-15

### Fixed

- Let a readonly or audit role record its own protocol calls: the pi pre-tool hook now allows exactly one `backlot verdict|block|progress|tell|report|msg|ask` segment (optional leading `cd`, optional `echo |`, heredoc stdin), while file writes, a second command, backgrounding and substitutions stay refused. Supervision audits cast with `permission_profile = readonly` could not submit a verdict at all before this.

## 0.6.64 — 2026-12-14

### Fixed

- Let a supervised delivery merge even when its readonly audit branch shares the same commit: the audit branch starts at the delivery end and carries no commits of its own, so the tip check refused the delivery merge itself. Naming the delivery branch now merges it; the audit branch, an unrelated alias at that tip, and a delivery still pending supervision keep refusing.

## 0.6.63 — 2026-12-14

### Added

- Upgrade `omp` (`oh-my-pi` v19.4.7+) to first-class parity with `pi`: native OSC 7501 (`terminal.programStatus: true`, `mid_turn_revision: false`), pre-assigned `--session-id` (`Discovery::Argv`), native token-threshold compaction (`compaction.thresholdTokens` in `omp-config.yml`), fail-closed `omp-guard.js` + `omp-hook.sh` + 3-verdict `backlot hook omp` with `ctx.ui.confirm` approval (`enter`/`esc`), `omp-signals.jsonl` + `omp-sessions/*.jsonl` live & historical usage capture, `~/.omp/agent/models.yml` fallback pricing, and structured `pi`/`omp` JSONL transcript extraction for `handoff`.
- Add native `pi` compaction control via `pi-agent/settings.json` (`CompactionControl::SettingsFile("settings.json")`), deriving `reserveTokens` from `models.json` `contextWindow - target_tokens`.
- Add stage-managed idle context rotation for non-compacting fixed roles (`director`/`producer`) and automatic fresh-session stop-loss reset for build actors entering repeated rework rounds (`delivery >= 3` at `>= 120k` context) in `reconcile/context_rotate.rs`.
- Ingest `pi-signals.jsonl` and `omp-signals.jsonl` in `backlot metrics` alongside `signals.jsonl`, and load fallback per-model token prices from `~/.pi/agent/models.json` and `~/.omp/agent/models.yml` (overlaid beneath explicit `[prices]`).

### Fixed

- Disable unattended background LLM/daemon overhead in `omp` roles (`--no-skills --no-lsp --no-title --no-rules`, `composer.predictions: false`, `spelling.autocomplete: off`, `recap.enabled: false`, `ttsr.enabled: false`, `providers.cacheWarming: off`, `mcp.enableProjectConfig: false`, `dev.autoqa: false`, `update.auto: false`, `telemetry.otlpExportEnabled: false`) and isolate `PI_CODING_AGENT_DIR` (`omp-agent`) on both hub and remote machine roles to prevent concurrent SQLite lock errors.
- Stop waking `producer` for quiet `consult-copy` notifications (piggyback them onto the next real wake) and suppress superseded `ChangesRequested` audit verdict copies when a newer delivery already exists.

## 0.6.62 — 2026-12-14

### Added

- Add numeric per-turn usage capture for `pi` (`roles/<role>/pi-sessions/*.jsonl`) on turn settlement (`Work::Waiting`, fingerprint-throttled) and role close/exit, plus read-only historical fallback in `backlot metrics` deduplicated by `(ts_ms, session)`.

### Fixed

- Fix `metrics` coalesced wake accounting (`metrics_wakes`): fold same-role `MessageDelivered` settle bursts (adjacent gap <= 500 ms with messages queued before the batch started) into one `CoalescedDigest` wake reporting the true `coalesced_events` count, and ignore duplicate `MessageDelivered` crash-retry entries.
- Fix `devin` close-time usage loss (`usage_devin_db`): fall back to indexed read-only SQLite `json_extract` queries on `~/.local/share/devin/cli/sessions.db` (following `sessions.main_chain_id`, with `sqlite3` -> `python3` fallback) whenever `transcripts/<session>.json` is missing or stale on mid-turn closes.

## 0.6.61 — 2026-12-14

### Security

- Close shell lexer and wrapper bypasses across `guard_shell_lex`, `hook_pi_deny_redirs`, `readonly_cd_semi`, and `guard_shell`: fail closed on top-level ANSI-C quoting (`$'...'`), stop parsing `<(`/ `>(` inside double quotes, require raw redirection prefixes before swallowing `&`, harden `env`/`exec`/`eval`/`timeout`/`sshpass`/`nice`/privilege unwrapping, and run `check_segment_self_approval` after prefix/redirection stripping.
- Harden read-only, `verify_allow`, and permit proofs: reject `printf -v`, check both POSIX logical (`cd -L`) and physical targets in `readonly_cmd`, validate `jq -f`, block symlink-following flags (`-L`/`-R`) and `find -- -link`, switch `verify_allow` to strict per-tool allowlists, resolve dangling symlinks in `permit`/`cursor`/`guard_git_env`, enforce full role `GitContext` in `permit_auto`, and verify cast membership in `guard_machine`.
- Harden Git, SSH/remote, and outward rules: block `-c` shell aliases and `$`-positional alias bypasses, inspect local/worktree Git config with `--show-scope --includes` across includes/worktreeConfig/executable keys, refuse `--git-dir`/`--work-tree`/`--bare` on push and outward cards, block `git send-pack`/`http-push` and transport plumbing, reject `?`/`#` URL authority confusion and fix IPv6 parsing in `push_policy::remote_repo_key`, tighten `is_read_only_git_cmd` (`git config --`, `git grep -O`, `git reflog`), close SSH/rsync/sftp/ssh-copy-id/gh/npm/cargo/socat bypasses, and bound `GIT_CONFIG_COUNT`.
- Harden Pi hook engine, runners, and CLI ancestry gates: close Python triple-quote `#` and `sed` `s///e`/`[...]` escapes, rewrite `role_vars_stable` with lexed mutating-builtin blocking, gate `line_is_remote_only` and `apply_permits` on writable verified non-audit roles, stop non-hollywood prefix short-circuiting in `pi-hook.sh`, drop `git merge` for readonly directors, track cwd/`cd` in `check_hard_deny`, strip/reject raw `\r` & C0/C1 controls in `pi-guard.js`, fail closed on `>1 MiB`/malformed `claude`/`cmd` `PreToolUse` stdin, run `ProcessAncestry` gates before `remote_doc_cli::route`, and make `studio prune` strictly user-only.
- Harden outward card binding and execution: match `gh`'s real remote precedence (`gh-resolved`/`upstream`/`github`/`origin`) and pflag `-H`/`-B` parsing, bind all pushed refspecs and bulk ref snapshots in `outward_stale`, sanitize `person_exec_env` and remote outward env, verify remote canonical containment on machine studios, and enforce `validate_cast_readonly_roots` in `draft` and `hcard_new`.

### Fixed

- Fix `supervisor --fresh` restart infinite close/resume loop (`5489a0c5` merge conflict), non-fresh restart loop on sessionless roles, and `DesignNotSigned` deadlock on stage-spawned follow-ups during supervision skip.
- Gate restart cap on actual executed restarts (`RoleState.restarts`), drop `restarts` from default `status --json`, preserve `RESTART_CAPPED` across `Live -> Lost`, check actor identity before resuming a recast role, restrict supervisor consult chaining to delivered consults, and prevent stale verdicts from resurrecting terminal tasks.
- Reload state after delivery settlement and reconcile stops so same-tick stale drops and stopped-terminal deliveries cannot race; settle finished `outward_running` cards in two passes so Hollywood append failures cannot double-execute outward commands; preserve exit-0 completion during SIGTERM grace.
- Spawn director follow-ups on `DisputeDecided::Overrule`, fix close-time usage double-counting and `cwd` fallback, avoid audit task ID collisions, count `RoleResumed` and machine `STOP:` in `refusal_help`, create `studios/` on staged `studio restore`, fix `--file -` in `stdin_stage`, compare GitHub repos case-insensitively, drop queue-time nudge deltas, retry `EEXIST`/`EINTR` in `fsutil`/`store`, and cache per-role `last_wake_seq`.
- Harden `hc-tui` and `hc-proto`: validate live inventory and role ownership in `cast_activate` and click hits, hold owning `Arc<Document>` clones in `panel_summaries_cache` (eliminating pointer-reuse ABA), restrict `DirPrompt` classification to answerable permission prompts, fix Call Sheet `r`/`Enter` routing and `sheet_summary` machine lookup, preserve studio focus during restart churn, replace bounded `Watcher` command channel with lossless `AtomicU8` + `Notify`, and force `LC_ALL=C` for git branch probes.

## 0.6.60 — 2026-12-14

### Added

- Fill launch telemetry on `role.started`/`role.resumed` (`prompt_bytes`, `compact_tokens`, `conversation_db_bytes`) and flush turn usage on the local `Stop`, `Close` and `Lost` exit paths, so audit and supervisor tokens reach the usage table instead of `+miss`.
- Bake the four-step supervision audit template and its `<= 18` tools / `<= 6` LLM steps budget into `prompts/supervisor_audit.md`.
- Start a fresh supervisor consult session by default within a configurable same-task window, and keep a design-signed obligation owed across automatic audits.
- Remaining Wave 0 packages: outward cwd provenance and missing-target diagnostics, read-only `backlot` subcommands in the readonly profile, git/ssh override refusal, and the W0 closure set.

### Changed

- Restore the quality-first built-in compaction defaults (`producer`/`director` 220k, `writer`/`supervisor` 180k, `actor` 160k) and pin them with a policy lock: token pressure is answered by tightening tool and step budgets, never by lowering compaction.

### Fixed

- Unify the restart budget on the W0-R2 `restart capped` gate and drop the duplicate `cannot resume` variant, so one mechanism caps restarts across the live, lost and closed arms.

## 0.6.59 — 2026-12-13

### Added

- Require a substantive supervisor audit body before a pass verdict is archived, and refuse vacuous supervision pass reports in the model.
- Unify runner `Profile` parsing and `RoleGrants` policy in one place, and keep a design-signed obligation owed across automatic audits.

### Fixed

- Make the writable-actor auto-allow proof fail closed and track `env` shadowing; end `sed` label, branch and script-reading arguments at whitespace and prove read commands stay inside the read roots.
- Fail closed when agy pre-tool recording fails, gate stage auto-answer on user-owned prompts only, and make permission approvals strictly user-only.
- Cap a role's restarts inside the restart window and raise the `restart capped` attention instead of a close-and-resume pair every tick.
- Let fixed pi roles write their own scratch and read their role roots, and keep role scratch expansion fail-closed on assignments.
- Keep a fresh restart from resuming a closed writer, and fail closed on ledger, delivery, environment, daemon-listing and remote fast-path edge cases.
- Make staged studio restores, atomic writes and migration backups crash-durable.

### Changed

- Prompt roles to lead internal reports with plain language before ids.

## 0.6.58 — 2026-12-11

### Fixed

- Clear open launch, resume, prep, and work-area refusal attentions in the same append as `role.started`/`role.resumed`, and let reconcile clear any such attention still open on a live role (`role live`), so a role that recovered no longer keeps a stale `needs you` badge.
- Rank a role's open attentions as user-owned `permission prompt`, then `needs you`, then `stuck`, then `info` in `role_open_attention`, so `attention_seq`, `attention` and `attention_detail` always describe the same attention that sets `attention_user`.
- Offer `x clear` on Call Sheet `needs you` role rows that carry an open attention, opening the `attention clear` confirm with the attention's reason in its body.

## 0.6.57 — 2026-12-10

### Added

- Add studio-level strictly read-only external directory roots (`readonly_roots` in `cast.toml`, `StudioCreated`/`StudioCast`, `StudioConfig`, and `GuardSnapshot`) checked at cast time against filesystem root, `$HOME` ancestors, state directories, and secret paths, sanitized at runtime, and wired solely into read-only hook/git allowances without granting any write permission.

### Fixed

- Enable `hook_pi_allow` worktree/scratch auto-allows and `verify_auto_allow` (`GuardSnapshot.verify_auto_allow`) for `--machine` roles instead of gating them out by `is_machine_role`.
- Enforce `ctx.read_roots` on non-in-place `sed` file/script operands (`check_sed_inplace`), add `wc` and `sha256sum` to `READ_PROGS`, and exclude `readonly_roots` from `guard_git::throwaway_pair_root` so directories under `/tmp` stay non-writable to mutating git commands.

## 0.6.56 — 2026-12-11

### Added

- Support optional `--follow-ups` specs on accepted reviews and passing supervision verdicts (`follow_up.rs`, `role_wire.rs`, `follow_up_spawn.rs`): additive ledger fields (`LEDGER_VERSION = 1`) with reader-first `Unknown` tolerance, four write-time validation gates (declared checks, low severity only, known category, and bounded unique item/file metadata), anti-anchoring hiding of director follow-up items from audit briefs, and atomic low-priority `<task>-fu<n>` task spawning via `store::append_many` on final accept (unsupervised, passing supervised, or skipped supervision).

### Changed

- Update `director.md`, `supervisor_audit.md`, and `skills/backlot/SKILL.md` to document `--follow-ups` acceptance rules, hidden director items, and spawned low-priority follow-up tasks.

## 0.6.55 — 2026-12-10

### Added

- Coalesce queued stage deliveries to `Waiting` roles across an 8-second window (`deliver.rs`, `daemon.rs`, clearing stale deadlines on machine-down and inactive-ledger paths and guarding auto-park while coalescing is pending) and wrap wakes with immutable incremental studio-delta digests (`wake_digest.rs`, `messages/wake-<seq>.md`, `messages/digest-<top>.md`).
- Add compact output rendering for `backlot check-run` (`check_output.rs`) and default-compact `backlot status` with `--full` expansion (`render_compact.rs`), plus a 25-line cap guidance for audit verdict reports (`supervisor_review.rs`).

### Changed

- Tighten role prompt templates (`actor.md`, `director.md`, `producer.md`, `writer.md`, `supervisor.md`, `hollywood-cli.md`) and `SKILL.md` for incremental wake digests, compact `check-run`/`status --full` usage, and concise audit reports.

## 0.6.54 — 2026-12-10

### Changed

- **Official `hc` 0.1.23 and private scratch state** (from `hc-tui` #122, taken parts): the official test-core pin moves to 0.1.23 (`d2148434`), spawned cores no longer inherit `OSC7577_TOKEN`, and Unix scratch state directories are created at mode `0700`, with an offline `hc-vt` reconnect-notice overwrite regression test. `README.md`, `.github/pages/index.html`, and the fork `0.1.21-followcat.1` reference stay backlot's own.

### Fixed

- **Incremental terminal status timestamps** (from `hc-tui` #121): incremental status events now apply `status_ms` — an explicit `null` clears it, while an omitted key from an older core keeps the prior timestamp.
- **Unchanged automatic workspace rename** (from `hc-tui` #123): confirming the workspace rename dialog without changing an automatic label no longer marks the workspace as user-renamed.
- **Opaque workspace labels** (from `hc-tui` #124): opaque generated space ids no longer become display labels or promotion seeds; a truly folderless unadopted space keeps its raw fallback, explicit custom labels stay untouched, and a root-folder terminal shows `/`.
- **Machine list after connect** (from `hc-tui` #125): a successful `machine.connect` on the viewed core refreshes the machine list immediately instead of waiting for the next heartbeat, without re-fetching watched documents.
- Route `agy` `PreToolUse` classification (`hook.rs`) through `effective_hook_cwd` (matching `cline`, `cmd`, and `claude`), give tool-call-scoped `cwd` fields precedence over the enclosing workspace `cwd` (joining relative tool paths onto the session `cwd`), normalize a missing-payload fallback `.agents/` directory containing `hooks.json` to its parent workspace, and refuse outward `Card` verdicts whose target working directory does not exist instead of claiming a card was queued; also clarify `backlot ask --run` refusals (`hcard_outward_ask.rs`) when backlot's `git`/`gh` guard policy already permits the writable command without a card.
- Return the cached `Arc<Vec<MachineSummary>>` directly from `App::panel_summaries()` (and clone only the matched studio in `sheet_summary()`), eliminating the remaining per-frame deep clone inside `update_hint()` (`draw_overlays.rs`) and across all other TUI callers.

## 0.6.53 — 2026-12-10

### Added

- Auto-allow verified, writable, non-machine hub `pi` task actor shell commands in `hook_pi` (`hook_pi_allow.rs`) once all existing fail-closed hard-deny guards pass, while continuing to prompt (`ask`) for network utilities (`curl`, `wget`, `nc`, `ssh`, etc.), environment dumps/probes (`env`, `printenv`, BSD `ps` env flags, inline interpreter `os.environ`/`process.env`/`/proc/` access, including behind `uv run`), shell/interpreter targets outside allowed roots, and mutations, write redirections, or explicit directory reads escaping the role's worktree and scratch/tmp roots. Readonly, audit, fixed, hollywood, and `--machine` roles keep their prior policy.
- Extend the read-only shell classifier to permit `pwd` (`-L`/`-P`), read-only `date` formatting, `python`/`python3` `-V`/`--version`, `sh`/`bash -n <file>` syntax checks inside allowed roots, `git merge-base`, and `git rev-list`, and allow `uv run --no-sync`/`--offline` with in-worktree `--directory` plus trailing read-only filter pipes (`2>&1 | grep|rg|head|tail|wc|sort|uniq|cut|tr`) under `verify_auto_allow`.

### Changed

- Set `TMPDIR` to `<role_dir>/tmp` (created mode `0700`) for launched `pi` roles so truncated bash logs land inside the role's read-only root.
- Omit `recent_progress` for non-parked `closed` roles in the published summary document (`summary_build.rs`), sharply reducing serialized document size on long-running studios while keeping `progress` intact and preserving trails on live and parked seats.

### Fixed

- Restrict the `readonly_cmd` environment-assignment check to the command word so arguments containing `=` (such as `rg -l "key=val" file`) stay auto-allowed.
- Key `panel_summaries_shared()` strictly on `backlot` summary document identity/version and machine-name order instead of the full `view_inputs` hash, switch hot TUI navigation, Lot panel, Cast, and view-sync callers off deep-cloning `panel_summaries()`, reuse loaded summaries in `show_studio_rest_with()` without redundant `sync_lot()` passes, and exclude `parked` studios/roles from `studio_still_seating()` so stepping past parked studios stays fast and stops latching `ns_pending_focus`.

## 0.6.52 — 2026-12-10

### Added

- Extend the read-only shell classifier (`readonly_args.rs`, `readonly_git.rs`, `readonly_cmd.rs`) to auto-allow strictly numeric `sed -n` line/range print slices (rejecting `-i`/`-e`/`$`, execution/write commands, and trailing flags unless after `--`), single-flag `git cat-file -t|-s|-e|-p <object>` lookups, and ungrouped `cd <dir> && <readonly>` chains targeting directories inside the role's allowed roots (with only `&&` or `|` separators following `cd`).

### Changed

- Remind actors in `prompts/actor.md` to pass `offset`/`limit` to their built-in file-reading tool instead of shelling out to `sed`.

### Fixed

- Exclude fileless prompt-linked advice asks (`prompt.is_some()`) from `studio_exchange` so answered permission-prompt advice rows no longer appear as stub `director → user ?` lines in the dock timeline (live advice remains attached inline to the role's open prompt).

## 0.6.51 — 2026-12-10

### Added

- Support quoted filter/subset arguments in `backlot check-run`, alongside cast-level `check_timeout_s` and opt-in (default-off) `verify_auto_allow` worktree hook auto-approval (`verify_allow.rs`, fail-closed on corrupt ledgers and rejected for machine roles).
- Provision per-role scratch directory (`ROLE_SCRATCH_DIR`), `pending_init_dirs` containment for `git init`, additional read-only git guard probes, and actionable refusal guidance (`refusal_help.rs`) with a turn flood cap and N=3 loop breaker.
- Extract hook status tokenization into `hook_status.rs` and update role prompts (`actor.md`, `director.md`, `supervisor_audit.md`, `writer.md`) and `SKILL.md` for `check-run` subsets, `ROLE_SCRATCH_DIR`, and refusal-loop rules.

## 0.6.50 — 2026-12-10

### Added

- Interactive shell permission approval for `pi` (`@earendil-works/pi-coding-agent` `1.9.0`): `backlot hook pi` emits 3-verdict decisions (`allow`, `ask`, `deny`), pre-allowing provably read-only commands, remote-only commands, exact single-line `[[checks]]`, and remembered `PermitKind::Shell` grants while hard-denying sensitive targets (`env`, secret paths), and `pi-guard.js` opens `ctx.ui.confirm` on `ask` (failing closed headless and declining single calls with `Command denied by permission prompt` while keeping the `pi` session `live`).
- Border-bounded `pi` permission panel detection (`work_pi::find_panel`) and OSC 7501 `blocked`/`permission` gating (`permission_pi::episode_ready`): maps `enter` / `esc`, accepts `pi 1.9.0`'s `escape/ctrl+c cancel` footer hint, re-validates cursor selection (`→ Yes` vs `No`) before confirming, and limits screen-only fallback to when OSC 7501 status is `None` or `blocked`/`permission`.

### Changed

- `backlot ask --run` refusal guidance now inspects `caps::can_answer()` rather than hardcoding non-answerable runner names.

### Fixed

- `backlot ask acknowledged` (the Hollywood `x` mark-read action) now maps onto `plugin.backlot.req` in server mode instead of failing with `not available through the server yet`.
- A remote machine's workspace tagged only with an opaque 32-hex `herdr.space` id (from `hc-tui` #116) now displays its terminal's folder name in the sidebar instead of the raw id, and is not marked as user-renamed.

## 0.6.49 — 2026-12-10

### Added

- `backlot metrics` explains where a studio's agent time goes. Each role wake is attributed to its reason (dispatch, review, rework, supervision verdict, permission prompt, guard trouble, nudge, design round, coalesced digest, role or user mail, role start), and accepted tasks get an economy table: wakes, LLM calls and tokens per stage. LLM calls are now recorded from the runners' turn transcripts, and a role's own `backlot status` calls are tagged in its hook log, so polling shows up in the counts.
- **Official-`hc` workspace branch probe** (from `hc-tui` #102): when connected to an official `hc` machine without `repository_facts`, the sidebar displays each workspace's Git branch via a read-only `machine.exec` `git rev-parse` probe while leaving non-repositories, `$HOME`, and denied/unsupported exec blank.
- **Custom command focus env vars & local targeting** (from `hc-tui` #72, #94): `[[keys.command]]` `popup`, `pane`, and `shell` commands, plus persistent floats, receive `HC_FOCUSED_TERMINAL`, `HC_FOCUSED_MACHINE`, `HC_FOCUSED_SPACE`, and `HC_FOCUSED_TAB` (`shell` commands only when referenced, requiring a POSIX shell). `machine = "local"` (for `shell` and non-persistent `popup` commands) runs on the connected core's machine instead of the focused pane's machine — with `--remote`, that is the SSH/core host, not the client computer.
- **Grouped agent space folding** (from `hc-tui` #78): space headers in the non-studio agents panel can be folded and unfolded to collapse or expand their grouped agents.

### Changed

- A supervisor's audit of a rework delivery no longer lists the director's findings in its `Rework delta`, so the audit judges the delivery on its own instead of anchoring on the director's review.
- **Single-line keybind help rows** (from `hc-tui` #74): keybind help overlay rows lay out each keybind and label cleanly on a single row.

### Fixed

- **Re-formed folder space adoption** (from `hc-tui` #87): adopting a re-formed folder space creates a fresh tab instead of reusing a live previous generation's tab.
- **Cross-machine Peek keep guard** (from `hc-tui` #77): refuse Peek keep for a terminal on a different machine than the focused one.
- **Mouse selection hover bleed** (from `hc-tui` #106): suppress `1003` any-event `Moved` hover packets from reaching a pane while a local mouse selection drag is active (preserving both `Shift+drag` and `Alt+drag`).

## 0.6.48 — 2026-12-09

### Added

- A native `pi` runner (pi 1.8.0). Cast it like any other runner with a `<provider>/<id>` model, for example `opendesign/deepseek-v4.1-flash-eco`; the effort maps onto `--thinking` (`none` becomes `off`). Each role gets its own `pi-agent` and `pi-sessions` directories, with only `models.json` (and `auth.json` when it exists) linked in from `~/.pi/agent`, resumes by session id, and reports its status natively. A fail-closed guard extension refuses every tool call it cannot prove allowed: `bash` commands go through `backlot hook pi`, the same read-only classifier the other runners use, and interactive `!` shell commands are cancelled. HTTP 429 errors count as rate limits, and a tool that keeps failing on dropped arguments stops the turn instead of looping. See `docs/studio/runners.md`.

### Changed

- Rework reviews are scoped to what changed. A director's `delivered` notice for delivery 2 or later now carries a `Rework delta` section: the commit range since the previous delivery, the files it touched, and the findings still open. When the director already accepted the previous delivery, the notice says so and asks only for those findings to be verified. A supervisor's audit brief gets the same delta plus a factual `Stage-verified evidence` section (stage check results with their logs, and the delivery's diff stat), and the audit prompt adds sampling rules so passing check suites are not re-run.
- Directors are told not to poll `backlot status` after accepting a supervised delivery: the stage now sends a `supervision-passed` notice when the audit passes. Studios upgrading keep their old passes quiet; only passes recorded after the upgrade send the notice.
- Actors keep rework history linear (new commits on top of the delivered ones, no amend or rebase), so the delta is exact.

### Fixed

- The shell guard shared by `cline` and `pi` refuses more secret reads: environment dumps (`env`, `printenv`, bare `export`, `declare`, `typeset` and `set`, `compgen -A export`), `/proc/*/environ` including `thread-self`, `.env.*` files, and the runners' own agent directories and guard files. `models.json` and `auth.json` are now treated as secrets only inside agent directories, so a project's own `config/models.json` stays readable and editable. Use `FOO=1 cmd` rather than `env FOO=1 cmd` in these roles.
- The read-only command classifier closes several bypasses: attached short-option values on `tree`, `ps -e` with more than one output format (procps then falls back to BSD parsing, where `e` prints environments), obsolete `tail +N` forms, and multi-bracket or mixed globs. `tar`, `git`, `du`, `stat` and `jq` flags are checked more exactly.

## 0.6.47 — 2026-12-09

### Fixed

- A role's own `backlot` commands now run the same program as its guard shims: every role gets a `<role>/bin/backlot` shim. On a machine studio this is the machine install's copy. Before, a role's `backlot tell`, `deliver` or `cast` ran whatever `backlot` came first on the machine's PATH, which `backlot machine install` never updates, so the roles could run a client many versions older than the hub.
- The machine menu's install/upgrade never downgrades a machine any more. It installed the newest release the client knew when it started, so an older client could replace a newer `backlot` on the machine. The install's probe now reads the machine's current version, and an older target is refused with a notice.

## 0.6.46 — 2026-12-09

### Fixed

- `cast` in a machine studio no longer refuses with `merge <task> into integration first` after the dependency was merged. The merge gate looked for `work/integration` on the hub's own filesystem, so on a machine studio it fell back to the bound repository, a separate clone that never holds the studio's branches. It now looks through the machine's `git`, as the deliver gate does.

## 0.6.45 — 2026-12-09

### Fixed

- A halted studio no longer freezes completely when a delivery is accepted into supervision. The stage tried to cast the supervision audit, the halt refused the cast, and that refusal aborted the studio's whole pass on every tick: queued messages stayed undelivered, machine roles got `hub unreachable` (exit 75) for every request, and rate-limit and stall attentions were never cleared. The audit now waits for the halt to lift, as it already did for an unsigned design.
- Supervision works in machine studios again. Session discovery reads the hub's own runner stores, so every role of a machine studio raises `session id not found` a minute after it starts; the supervision pass counted that as a failed audit, retried once, and then recorded `supervision skipped` for every delivery within two minutes. On a machine studio that attention no longer fails an audit; on a hub studio it still does.

## 0.6.44 — 2026-12-08

### Added

- `Alt`+drag in a pane copies the selection as one line: each row trimmed, rows joined with one space (none between two CJK characters). Programs such as agy wrap their own text and indent the continuation, so a plain drag over a long command copied its line breaks and indentation too.

## 0.6.43 — 2026-12-08

### Changed

- Experimental studios now carry a contrast-guarded teal ground across the Lot, cast header, rest card, studio header, Call Sheet rows, Hollywood frames/chips, and compact/mobile studio rows; standard studios and `--plain`/`herdr` chrome are unchanged.
- Prompt advice now rides on the prompt itself: `backlot ask --prompt <role> --advise allow|deny --why <text>` renders on the Call Sheet PROMPT row, closes with the prompt decision or attention clear, and never creates a separate ASKS row; free-form questions label `r reply`, `x mark read`, and `↵ read it` explicitly.

### Fixed

- Role prompts no longer tell directors or other roles to approve permission prompts or escalate them with free-form asks, and answering a prompt no longer leaves that stale ASKS row behind.

## 0.6.42 — 2026-12-08

### Fixed

- Devin studio roles may run every `backlot` command without a prompt, like roles on claude, cursor, cmd and cline. Before, Devin's judge stopped `backlot progress`, `guide` and `deliver` as outward sends, and the director had to escalate each stop to the person. backlot still refuses what a role may not do, and Hollywood keeps its narrow set.
- `studio park` and `studio unpark` now work through a backlot server (`--server`, and a TUI connected to a server core). Before, a committed switch to a parked studio in such a TUI failed with "not available through the server yet" and the rest card kept saying `waking producer…`; a refused wake now shows `wake failed: <reason>` on the card, and Enter retries.
- An actor in a machine studio (`studio new --machine`) can deliver again. The hub ran the delivery's git range check inline on its single-threaded runtime, so the check's `machine.exec` could not be sent before the 120 s client timeout: the delivery was refused with `has no work area` for a work area that existed, and every other role request waited meanwhile. The check, and a cast's dependency check, now run off that thread.

## 0.6.41 — 2026-12-08

### Fixed

- A supervision audit's brief no longer carries the director's verdict and conclusion, and the builder's report now comes after the acceptance criteria, labelled as claims to verify, so the audit judges the delivery on its own rather than anchoring on the call that already accepted it. In an experimental studio, audits get reviewer guidance (multiple comparisons, reused evaluation windows, leakage, conclusions stronger or weaker than the evidence) instead of the builder's, and the supervisor seat gets research guidance for consults.

## 0.6.40 — 2026-12-08

### Fixed

- Studio switching now shows the selected studio-at-rest card instead of retaining another studio's terminal; committed switches to a resumable parked studio wake it once, while keys, paste and mouse input never reach the hidden terminal. The MACHINES tree now marks the machine a studio actually runs on, including hub-ledger studios created with `--machine` and parked studios with no live terminal.

## 0.6.39 — 2026-12-08

### Fixed

- **Shared `cline_hook` hardening and agent-dir-only secret scope.** Normalised leading `./` path
  prefixes, added protection for `.pi`, `pi-agent`, `pi-guard.js`, `pi-hook.sh`, `.omp`, `omp-agent`,
  and `/proc/*/environ` (`self` and `thread-self`), blocked environment-dump forms (`env`, `printenv`,
  `--ignore-environment`, bare `export`/`declare`/`typeset`/`set`, `compgen`), parsed `--server` and
  `--via` value flags in `hole3_blocked`, scoped `models.json`/`models.yml`/`auth.json` hook secret
  matching to agent directories so project `<worktree>/config/models.json` stays readable and editable,
  rejected shell-meta control grants while `sh`-quoting direct `cline`/`pi` path permits, and
  tightened handoff to rewrite strictly quoted `signals=` lines.
- **Shared Rust read-only command classifier hardening.** Fixed `LongSpec` flag-kind definitions and
  unified flag scanning, enforced `tar --occurrence`, `git` short-flag allowlists (`-l`) and `branch`
  optional values, rejected `tree` attached short-option values (`NoAttachedValue`), narrowed `ps -e`
  BSD-fallback and format-parsing rules, rejected obsolete `tail` `+`-prefixed tokens, handled `du -P`
  and `stat --cached`, hardened `jq` checks, and added multi-bracket/mixed-glob rejection plus
  literal symlink path verification.
- **Parked studios stay in the Lot.** A parked studio whose tasks were all done has no live role, so the
  summary counted it finished and, once the document was over its size target, dropped it: parked studios
  vanished from the Lot and the Call Sheet. A parked studio now always reads live.
- **The hub's finished and archived studios show when connected to a server.** `studio list` (and
  `--archived`) was not available through the server, so a client connected to one drew no `finished (n)`
  or `Archived (n)` rows for the hub. The server answers it as a reader view now, and `backlot --server
  <host> studio list` works too.
- **Machine studio roles get the machine's dotenv files.** A role on another machine (`studio new
  --machine`) read only the `[runner_env]` strings of that machine's `~/.config/backlot/config.toml`, so a
  proxy kept in a dotenv file never reached it. Its `[env_file]` files (`default` and the runner's own) are
  now read on the machine beneath those strings.

## 0.6.38 — 2026-12-08

### Fixed

- **Studios park as intended.** Repo-note proposals waiting for their card, decisions for a closed writer,
  mail for an actor whose task is gone, and the last `job:` line of a closed role used to count as work in
  flight, so in practice no studio ever parked. Only mail the stage would deliver now and a live role's
  `job:` line block parking.

## 0.6.37 — 2026-12-08

### Added

- **Idle studios park.** A studio with nothing to do for 30 minutes (`[idle] park_after_s`, `0` turns it
  off) closes its producer and director terminals and records `studio.parked`, so a quiet studio stops
  holding two agent sessions. A message to the producer or director wakes only that role, with its recorded
  session, and closes it again five idle minutes after it writes to the ledger. New work (a task to cast, a
  writer, a consult, a role's next step) unparks the studio. `backlot studio park` and `studio unpark` do it
  by hand. Status, the panel, Hollywood and metrics show parked studios, and older ledgers replay unchanged.

## 0.6.36 — 2026-12-08

### Added

- **The server publishes a `backlot-lease` document on its core**, renewed every 5 s with a 20 s TTL and
  expired at once on `SIGTERM` or `SIGINT`. Clients count a machine's server as running while that lease
  is valid, so a server run by systemd outside any terminal no longer shows as stopped, and an idle
  client notices a killed server within about 20 s.

### Changed

- **`backlot server service --write` writes a sturdier unit:** an explicit `PATH`, an `ExecStartPre` that
  starts the session's `hc` core first, and `KillMode=process`. Run `--write` again and reload systemd
  to pick it up.

## 0.6.35 — 2026-12-08

### Added

- **Candidates and tasks can carry a difficulty tier.** A `[[candidates]]` entry takes `tier = "lead"` or
  `"support"`, and a `task.tier` ledger event records a task's tier before its first cast. A support-tier
  candidate is refused on a lead-tier task unless the cast records an override with a reason. This is the
  ledger groundwork: no command writes `task.tier` yet, so casting behaves as before until one does.

### Changed

- **Studio lists and the default cast for a new studio read ledgers through the cached studio state**
  instead of reading and replaying every ledger again, so `studio list` with many archived studios is
  faster.

### Fixed

- **An agy role's question or design summary is not taken as answered while its own turn goes on.** On
  top of 0.6.34, a turn boundary must hold for half a second before the role counts as waiting, and a new
  message right after a tool step is not read as the person's answer.
- **Stale terminal records of a running studio are cleared.** A record left by a role that was replaced,
  closed or is no longer wanted used to stay until the studio finished. The stage now clears it while the
  studio runs: after any role start, stop or loss, and every 15 ticks in case the core restarted.

## 0.6.34 — 2026-12-07

### Fixed

- **A role's question to you is no longer marked answered the moment it is asked.** agy reports every model
  call of a turn as a new prompt, so the next call right after `backlot tell user` read as the person
  answering in the terminal: the ask was closed within a second and never reached the needs-you list. In
  four days 19 asks across 5 studios were lost this way. Only a new message (agy's invocation 0) now counts
  as an answer typed in the terminal; the design watch reads the same signal and gets the same fix.

## 0.6.33 — 2026-12-07

### Fixed

- **Studio checks no longer freeze when a test touches the terminal.** A stage started in a terminal pane
  left its checks in that terminal's session as a background job, so a test that drives a terminal
  program (a TUI under test) was stopped by the kernel and the check sat until its timeout: every hc-tui
  `test` check ran out its full 55 minutes. Each check now runs in its own session with no controlling
  terminal.
- **`backlot metrics` counts an agy turn once.** agy reports a hook before every model call, so its roles'
  `turns` counted model calls: a director woken 29 times in 8 hours showed 416 turns. Only the first call
  after each message counts now (older agy lines still count per call).
- **`status --json` stops repeating settled review findings.** Only the newest review of an open task keeps
  its findings; earlier and closed reviews keep their verdict and a `findings_count`, a superseded review
  drops its conclusion, and only the newest delivery's check runs stay. Long studios' output shrinks by a
  fifth or more; `--full` is unchanged.

## 0.6.32 — 2026-12-07

### Changed

- **The studio you are on stands in a spotlight in the lot dock.** Its block gets a heavy, bold accent frame
  (`┏━┓`) over a warm wash, around its lit name sign, and the other studios' frames step down to a quiet muted
  line. Before, every frame was a similar brass and the current one was only a shade brighter. The selected
  (`╔═╗`) and entered frames still take over while the cursor is on the studio. 16-colour terminals show a bold
  yellow heavy frame with no wash.

### Fixed

- **Roles can fetch and push over an SSH git remote.** Git's own SSH transport (`ssh git@github.com
  git-upload-pack '…'`) was refused as a remote connection, so a role in a studio whose remote uses
  `git@host:` could not even `git fetch`, and asking for a card was refused as "already allowed". Transport
  to a repository the studio recorded now passes like an `https://` remote does; pushes are still judged
  by the push rules and the pre-push hook, and any other command on that host still needs a connection
  card. A recorded remote also still matches after its URL switches between `https://` and `git@host:`
  for the same repository.

## 0.6.31 — 2026-12-07

### Changed

- **The lot dock shows the studio you are on as a lit sign.** Its name sits on the warm marquee colour in bold,
  in the expanded block header, the stacked and compact rows and the collapsed strip, so it stands apart from
  the other studios at a glance. The old raised background was too faint to find. Text keeps at least 4.5:1
  contrast on every built-in theme; 16-colour terminals show it reversed.

### Fixed

- **Reading works when the TUI is connected to a server.** These reads used to fail with "not available
  through the server yet": a Hollywood entry on the Call Sheet, a design discussion, a delivery report, and the
  task sheet's status and records. They now travel over the server queue as a `read` request. The hub runs the
  same command the local TUI runs, and the answer comes back a page at a time, so a large design or status still
  arrives whole. `backlot --server` accepts `hollywood show`, `report show`, `msg show`, `status` and
  `records` the same way. Reads are not kept in the queue's dedupe log.
- **Push and PR cards no longer leave the person typing commands.**
  - An approved `git` card falls back to the person's `gh` login for `https://github.com` when no configured
    credential answers, for example when a credential cache expired. This happens through git's command scope;
    the person's git config is not changed.
  - A `gh pr create --head <branch>` card checks that branch's commit, not the proposing checkout's `HEAD`. A
    role on another commit, or with no local branch after a push by URL, got "not pushed to recorded remote"
    for a branch that was pushed. The card stays valid until the branch moves on the remote.
  - When a branch is on the remote at another commit, the refusal now names both commits.
  - Producer, director and actor prompts: a failed or refused card is the role's to fix with its own tools,
    then retry. If it fails again, the role reports the error. A role never hands the person a `git`/`gh`
    command to type.

## 0.6.30 — 2026-12-07

### Added

- **The Call Sheet reaches finished and archived studios.** `m` on the Call Sheet title, or a right-click on the
  lot pill, offers `Finished & archived studios…` (`f`). It lists every machine's finished studios, each opening
  its menu (reopen producer, sheet, requirement, records, delete), then each machine's archive, which opens the
  restore list.

### Changed

- **backlot binds no tab keys.** With Herdr's usual `new_tab = "prefix+t"`, `Ctrl+B t` opened a new tab instead of
  focusing the left tree. Every tab key is now ignored, both backlot's own defaults (`Ctrl+B c`, `Ctrl+B n`/`p`,
  `Ctrl+B 1..9`, `Ctrl+B T`, `Ctrl+B X`) and the tab entries of your Herdr config. `Ctrl+B t` always focuses the
  tree, and `Alt+Left`/`Alt+Right` reach the program. Right-click a tab to open, rename or close one; a split
  (`Ctrl+B v`, `Ctrl+B -`) still opens a studio shell.

### Fixed

- **Approving a card on the Call Sheet moves the selection to the next item to approve.** The applied card stayed
  selected after it left the list, so nothing was highlighted and the next key went to the first studio frame. The
  row that takes its place is now selected (the last row when it was the end), whether a card was applied or
  cancelled or an ask was answered; the selection leaves the waiting rows only when none is left.
- **Finished studios no longer vanish while the stage runs.** To stay under 64 KiB, the stage's document drops
  finished studios, and the client only read the ledger's studio list when a stage was down. A busy machine's
  finished studios then showed nowhere, neither in the tree's `finished (n)` group nor anywhere else. The ledger
  list is now read for every machine, and its finished studios join; a studio the document still lists keeps the
  document's state.

## 0.6.29 — 2026-12-07

### Fixed

- **A Devin rate limit now gets its `continue` when the reset passes, instead of waiting another day.** Devin's banner names the reset as a clock (`at 04:45 UTC`) and stays on screen until someone writes to it. Once that clock struck, the stage re-read the untouched banner as tomorrow's 04:45, opened a new `rate limited` attention and marked the account stalled for 24 hours, so the actor never resumed on its own. A struck clock re-read as tomorrow is now the same window: the stage sends `continue` on its retry pace and the account keeps the real reset.
- **A studio no longer freezes when a supervision audit comes due while its design gate is unsigned.** With `design_gate = "required"`, an accepted supervised delivery makes the stage spawn an audit task every tick — but `task.created`/`task.cast` are refused until the person signs the requirement's design, the refusal aborted the studio's whole pass, and the studio froze: no message deliveries, no screen scans, no launches, and the producer could never be told to write the design summary that unlocks the gate. Supervision spawning and audit retries now wait for the sign-off instead of erroring the pass, and the audit spawns on the first pass after the person signs.
- **A `gh pr merge` card merges exactly what the person approved.** A merge card used to carry the role's command as written: it named no head commit, so a branch pushed after the card was raised merged too, and it could name another repository or carry `--admin`. A merge is now carded only as `gh pr merge <number> -R <owner>/<repo> --match-head-commit <sha>`, with `-R` one of the studio's recorded GitHub remotes; the card shows that remote and `refs/pull/<number>/head`, and `gh` refuses a head that moved. `--admin`, `--auto`, `--delete-branch` and any other option are refused at once with the form to use, and an open merge card from an earlier version no longer runs.

## 0.6.28 — 2026-12-04

### Added

- **A studio's producer proposes the cards it needs.** For its own studio, a producer may propose cast, recast, restart, pause, resume, priority, close, reopen and finish cards (`backlot hollywood propose … --as producer`); the person still applies them in the Call Sheet, so no one types a person-only command. Global proposals (`studio-new`, `setup`, house rules) stay Hollywood's.
- **`gh pr merge` is a card, not a command for the person.** A role's direct merge attempt, or `backlot ask --run -- gh pr merge …`, now records a cardable outward request instead of a hard refusal; the person applies it and the merge runs as them. Other `gh` writes stay refused.

## 0.6.27 — 2026-12-04

### Fixed

- **The Agent skill notice no longer takes Enter or `d` from the rest of the app.** While a missing or stale skill notice was visible, a plain Enter installed the skill and `d` dismissed it even inside a task sheet, menu, dialog or pane, so an Enter meant to confirm an action installed skills instead. The notice now uses Alt+i and Alt+d, leaving Enter and ordinary typing to the focused surface.

## 0.6.26 — 2026-12-04

### Fixed

- **Alt+drag selects text inside a mouse-reporting pane.** tmux 3.4 keeps Shift for its own selection and does not forward `XTSHIFTESCAPE`, so the Shift gesture never reached backlot. Alt+left is forwarded by tmux to the application; backlot now treats Alt like Shift for the local-selection bypass, and asks for Shift capture whenever it owns the mouse.

## 0.6.25 — 2026-12-04

### Fixed

- **Shift+drag reaches backlot inside a mouse-reporting pane.** The host terminal kept Shift for its own line selection (Ghostty's default), so 0.6.24's local-selection bypass never saw the gesture. Backlot now sends `XTSHIFTESCAPE` (`CSI > 1 s`) while a reporting pane is focused and releases it (`CSI > 0 s`) when that pane loses focus or backlot exits; precise/soft-wrap/CJK extraction is unchanged.

## 0.6.24 — 2026-12-04

### Fixed

- **Shift+drag selects text in a pane that reports the mouse.** Devin, omp and other TUIs take the mouse, so dragging a Markdown transcript was forwarded to the program and never selected. Shift+left now starts the emulator's own selection (the xterm/kitty escape hatch), while the existing extraction stays precise, joins soft-wrapped rows, and snaps wide glyphs to whole characters.
- **Lost roles that are no longer wanted are closed.** A recast or a lost terminal could leave an old actor as `lost` forever, cluttering the cast (and counting against the slot total); reconcile now records `role.closed` once the ledger stops wanting it, with nothing to kill.

## 0.6.23 — 2026-12-04

### Fixed

- **omp roles keep the configured proxy.** 0.6.22 added `NO_PROXY=*` from a startup correlation; the real hang was the locked-keyring prompt, and with the session bus isolated omp starts through the inherited proxy (measured in a fresh hc terminal). The override is gone, so omp follows the same `[env_file]` proxy as every other runner.

## 0.6.22 — 2026-12-04

### Fixed

- **omp starts inside an hc terminal.** Startup sat in `discoverAuthStorage` while `Bun.secrets` opened a libsecret unlock prompt on the locked login keyring; an unreachable session bus (`DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent`) makes omp skip the vault, so the role reaches its composer (measured in a fresh hc terminal: 20 s to a completed turn).

## 0.6.21 — 2026-12-04

### Fixed

- **omp supports the `readonly` profile.** A read-only actor now runs on omp too: its overlay denies `write`, `edit`, `apply_patch` and `ast_edit`, and drops the actor's `git add`/`git commit` rules, so an audit cannot write through the new runner.
- **omp starts behind an inherited HTTP proxy.** Its startup auth/model discovery sat in `discoverAuthStorage` for minutes while the machine env carried `HTTPS_PROXY`; the adapter now sets `NO_PROXY=*` (and `no_proxy=*`) for omp, whose fetches reach the provider directly (measured: a 25 s start and a completed turn).

## 0.6.20 — 2026-12-04

### Fixed

- **omp roles keep their own SQLite stores.** Two live omp TUI sessions on one `~/.omp/agent/agent.db` made the second exit `SQLiteError: database is locked`, so a cast or recast of several roles left them lost with `cannot resume — no session id to resume`. Each role now gets its own `PI_CODING_AGENT_DIR` (`roles/<role>/omp-agent`) with the user's `~/.omp/agent/models.yml` symlinked in, so concurrent roles run and the provider key stays one file.

## 0.6.19 — 2026-12-04

### Added

- **omp is a runner.** A role can be cast to `omp` 19.4.1: `--model`, `--thinking` (`none`→`off`, up to `max`), a per-role `--config` overlay and a private `--session-dir`, with resume by the uuid in the session file name. The overlay runs `approvalMode: yolo` and makes bash fail closed through ordered `bash.patterns` (`match`/`approval`, the schema omp actually honours — `pattern`/`action` is silently ignored and prompts instead); `eval` and `ask` are denied, so an unattended role never lands on a prompt. The positional prompt is sent on resume too (measured: a code word was recalled).

## 0.6.18 — 2026-12-03

### Changed

- **An account shows its quota state per runner and model group.** `agy:default` read `STALLED resets …` while its Gemini roles were limited and its Claude roles ran normally, so the whole account looked unusable. A `backlot status` account line now splits by model group — `agy:default/gemini STALLED`, `agy:default/claude ok` — from each role's own model id, in `status` and `status --all`.

### Fixed

- **A read-only audit's delivery reaches the director in a studio that declares checks.** The director's `delivered` notice waited for a record of every declared check, but the stage never runs checks on a read-only audit (no commits), so the record never came: the notice was never sent and the studio sat idle with the audit unreviewed — `hc-tui`'s PR review waited two hours that way, with no attention raised. The notice now goes out at once and says the stage checks do not run on an audit.
- **The attention push to Hollywood names when the attention was raised.** An attention already in `backlot status` was pushed again as `attention opened` on a later tick (each push wakes Hollywood for a paid turn), and the push carried a time that made it look fresh. Each attention `seq` is still pushed at most once, and the notice body now says when the attention was raised and how long ago (`raised 08:55 (11m ago)`), so a push that lands after Hollywood already saw it reads as the old event it is.
- **A model picker no longer reads as "needs you" — and holds deliveries.** A `Switch Model` menu left open on a role's screen was recorded as `question: Orchestrator; needs the user`, and an agy role resting at an empty input box after its turn (its last report above) was recorded as `permission prompt — needs the user` with no command. A settings picker now holds the role's queued messages (the stage never types into the menu) without raising a question or a prompt; an empty input box reads idle. A permission prompt needs an approval control (an Allow/Deny or Yes/No choice) on screen; the empty-box correction is agy's only, so another runner's unrecognised prompt keeps its `blocked`.
- **A reply about a studio keeps its studio.** A `tell hollywood` line opened on a studio's Call Sheet row (a role, prompt or card) now goes out as `--about <studio>`, so Hollywood reads it as `[<studio>] …` and acts on that studio instead of taking it as a general instruction. A line composed from a general Hollywood row stays unprefixed.
- **A recast card can name a live actor again.** `backlot hollywood propose recast --person actor-<task>-c<n>` was refused with `no fixed role …` even though the guide documents actor keys for recast cards. It now accepts the actor the task's newest cast minted, the same rule `backlot recast --person actor-…` runs, and still refuses an unknown key.
- **Hollywood can dry-run a cast change again.** `studio cast set --file … --dry-run` is read-only, so it is allowed from any role — Hollywood's rules want the diff before it proposes a cast card. Applying a cast change still refuses every non-person caller.

## 0.6.17 — 2026-12-03

### Changed

- **Roles read less.** `backlot status` is about half the size by default (`status --json` on a busy studio went
  from about 300 KB to 160 KB), and `backlot guide <topic>` opens as a short outline; the full text and the recent
  progress and losses are still under `--full`. Role prompts are leaner too, and notice-backed fields no longer
  change a role's prompt hash, so a notice does not count as a prompt change.
- **Fewer producer wake-ups.** Routine notices to the producer are batched into one wake, and verdict copies and
  supervision disputes sent to it stay short.
- **Fewer permission prompts for actors.** When the studio's declared checks pin a cargo toolchain and target
  directory, an actor may run exactly that `cargo fmt`, `test` or `clippy` shape in its own worktree without a
  prompt; anything else (wrappers, extra variables, chaining, path or config flags) asks as before. Declared checks
  run through `backlot check-run` outside the role guard, never copied into the shell.
- **A read-only audit hands in its findings over stdin**, so an audit role never needs to write a file to report.
- **Usage for agy roles** is read per role.

## 0.6.16 — 2026-12-03

### Changed

- **Studio role peeks open on the bottom of the live screen.** The read-only peek now uses the studio's Deco frame, shows the rows and columns that fit with scroll keys and wheel control, marks cut rows, and keeps prompt answers plus open-as-tab and close keys on its footer.

### Fixed

- **Outward cards now work in multi-repository studios.** `git -C <member> …` and the new
  `backlot ask --run --cwd <member> …` choose one member inside the role work area, card
  inspection and execution use that member's repository, cards name the member beside the
  remote and ref, and a bare push from the workspace root is refused with the valid forms.
- Holding a key no longer freezes the screen, and the client uses far less CPU while agents work.

## 0.6.15 — 2026-12-03

### Added

- **`metrics` counts quality the way the supervisor sees it.** `first_pass_rate` now needs the director's accept on delivery 1 *and* no supervision send-back; the old director-only number stays as `director_first_pass_rate`.
- **Design-quality counters (`design`):** signed designs, rounds to sign, person inputs per round, and halts, requirement versions and design revisions after sign-off.
- **Per-role tokens (`tokens`):** at each turn end the stage reads numeric usage from the runner's own session file (Devin, Command Code, Claude, Codex). Totals are per role and per bucket, with costs when a `[prices]` table is set. A runner whose usage cannot be read shows `null`, never 0; agy is not read yet.

### Changed

- **`backlot check-run` runs declared checks outside the role guard,** with the same environment as delivery checks. Actors can now run git-touching test suites before they deliver. Prompts tell roles to use `check-run` for declared checks rather than copying a check's command into their shell.

## 0.6.14 — 2026-12-03

### Fixed

- **An agent's own prose no longer reads as a rate limit.** `try again in`, `try again at` and `retry after` now count only with a wait right after them (`30s`, `3:00 pm`, `a few minutes`). A Devin actor whose delivery summary said "retry after flush" was held as rate limited and would have been sent `continue` after it had delivered.

## 0.6.13 — 2026-12-02

### Fixed

- **Roles are no longer marked rate limited by a usage meter.** Devin 3000.16 prints `Pro · 78% remaining (resets in …)` when it starts, and agy's `Models & Quota` panel labels its meters `Weekly Limit Remaining`. The stage read both as a limit: freshly started Devin roles were held and nudged with `continue`, and an agy role with its quota panel open was raised to you as "weekly limit exhausted". A `% remaining` meter now counts only at 0 %, and an open agy quota panel counts only when one of its meters is at 0 % (a weekly one still goes to you at once).

## 0.6.12 — 2026-12-02

### Added

- **A finished studio can continue with another repository.** `backlot studio member add` now accepts a calm finished workspace studio, and on a finished single-repository studio it converts the original binding into a workspace member while adding the new repository. The original checkout stays where it is, integration and delivery branches remain available, clean terminal work areas are pruned, and `--dry-run` shows the plan before anything is written.

## 0.6.11 — 2026-12-02

### Added

- **Add a repository to a running studio.** `backlot studio member add --member <path> --reason <why>` (or `--new-repo <name>`)
  adds one repository to a studio started with `--member`, without restarting anything: running tasks, the director and
  the integration area get it at once, and the roles are told. Only you can run it. If any step fails, only what the
  command created is removed. A studio started with `--repo` still can't take a second repository.

### Fixed

- `studio cast set` and `studio check add` now refuse `[[checks]]` in multi-repository and no-git studios, where the stage can't run them.
- **Idle studio chrome animates more cheaply.** Spinners, queued-work cues and the opening card now share one 4 Hz animation clock, and animation-only frames reuse the composed Lot/Hollywood cells for that spinner phase instead of laying out those overlays again. The server also reuses an unchanged local `signals.jsonl` tail while sampling live roles, and appending to a large ledger scans only its tail chunk to detect a torn final line.

## 0.6.10 — 2026-12-02

### Fixed

- **The stage and server no longer crash on a clock followed by non-ASCII text on a role's screen.** Screen normalisation sliced two bytes after a clock such as `17:52 已完成` to look for `AM`/`PM`, which panicked inside a multi-byte character and ended the whole server.

## 0.6.9 — 2026-12-02

### Fixed

- **The server and TUI use far less CPU on large studios.** Studio and Hollywood ledgers now replay incrementally from the bytes appended since the last read instead of reparsing whole `events.jsonl` files for every pass and append; unchanged ledgers are reused. The TUI also batches queued keyboard repeats into one input turn, so held keys no longer pay one frame per repeat.

## 0.6.8 — 2026-12-02

### Added

- **`backlot check-run [<name>]` runs declared `[[checks]]` on demand in a role's work area.** Actors in `work/<task>` and the director in `work/integration` can run all declared checks or one named check under the stage's `check_env` and `timeout_s` (refused outside a work area), saving raw logs under `roles/<role>/check-runs/<unix-ms>-<name>.log` (20 newest kept), printing at most 6 KB per check (status, duration, up to 40 failure-marker lines, last 60 lines, and log path), exiting non-zero on failure, and recording nothing in `events.jsonl`. Pre-allowed on every runner allowlist and in permission auto-approval without allowing arbitrary `-- <cmd>` execution.
- **Prompts now teach `backlot check-run` and compact task sizing.** Actors see `backlot check-run` whenever a studio declares `[[checks]]`, and the director sees `backlot check-run` for integration checks plus concise task-sizing guidance (~200 tool calls, 4–6 files, shared prerequisite tasks via `--depends-on`, and targeted test commands).

### Changed

- **Role prompts and studio docs now ask for `backlot progress "<what>"` only before long or multi-step work, and once at the end of a turn in which no other `backlot` command ran**, replacing the old step-boundary rule across every role prompt (including `hollywood.md`, removing its conflicting rule) and studio documentation.

### Fixed

- The floating terminal is wider: a percentage size is now a share of the whole window, so `80%` covers
  80 % of it and may cover the sidebars. A size in cells still means exactly that many cells.
- The mouse wheel scrolls the floating terminal's history, unless the program in it reads the mouse itself.
- Selecting text in the floating terminal is fast. Dragging past its top or bottom edge scrolls, and the selection
  stays on the same text when new output arrives.
- **Supervisor audits now look at the delivered code.** Before, the files and tests in an audit task's folder were the pre-delivery integration version, so an audit only saw the new code through git diffs; the audit folder now starts at the delivery's end commit (per changed member in a workspace, falling back to integration if unresolvable).

## 0.6.7 — 2026-12-02

### Added

- **Role sessions compact at a set size, so long tasks stop re-reading huge contexts.** Set `[compaction]` in a studio cast file (`actor`, `writer`, `supervisor`, `director`, `producer`, in `64000..=1000000`) or `[hollywood] compact_tokens` in `config.toml` — defaults are `160000` for actors, `180000` for writer/supervisor, and `220000` for director/producer/hollywood — forwarded to `agy`, `codex`, and `claude` sessions while leaving unsupported runners flagged with a note. Updating `[compaction]` takes effect on the next start or resume without restarting or recasting live roles.
- **`backlot metrics` shows tool calls per role.** Each hub studio and the `--all` report now stream `signals.jsonl` in full across `--since` to report tool calls and prompt turns per role bucket (`build_actor`, `audit_actor`, fixed roles, and `hollywood` in the core-wide view) along with `p50`/`p90`/`max` build-actor calls per accepted task, while remote machine studios report `n/a` / `null`.

## 0.6.6 — 2026-12-02

### Fixed

- **`backlot verdict`, `backlot dispute` and `backlot house-rule` work again.** The installed binary refused all three as an unexpected argument. Automatic reviews could not record their verdict and stayed blocked, and house rules could not be listed or changed. A test now checks every command the parser knows against the binary's routing.
- **Recasting the supervisor now also changes who runs its automatic reviews.** Audit tasks kept using the supervisor the studio was created with; they now use the supervisor's current runner and model. A delivery made under the recast supervisor's identity is also no longer sent to it for review.

## 0.6.5 — 2026-12-02

### Added

- **House rules let you correct a role's habits with no release needed.** When you give a lasting correction or the same coaching recurs across studios, Hollywood can propose a `house-rule` card scoped to the right roles and studio kinds; once you apply one, every matching role works with it immediately in its prompt and live idle roles receive one update notice. Run `backlot house-rule list` or `backlot house-rule show <id>` to read them, or `disable`, `enable`, and `remove` to manage them.

### Changed

- **Hollywood and the agent skill now say that a studio's repositories are fixed when it is created**, and show how to pass several with `--member` and `--new-repo`. Hollywood also points you at a role's connection card when you ask why the role waits.

### Fixed

- **`studio delete` now removes a studio's clean worktree even when the repository has submodules.** When git refuses to remove a clean worktree because it contains submodules (`studio delete` and `studio prune`, including `--member` workspace worktrees), backlot now retries once with `--force` after confirming `git status --porcelain` is clean; dirty worktrees and unmerged branches are still kept unless `--force` is passed.

## 0.6.4 — 2026-12-02

### Fixed

- **The server stays connected to the core while it starts agents.** Starting several roles at once kept the server too busy to listen, and the core cut it off; the server now listens on its own thread, so a batch of role starts no longer drops the connection.
- **The server no longer stops every few minutes on a busy machine.** With many agents running, the server fell behind on the core's event stream and the core cut it off, stopping every studio on the machine until someone started it again. The server now keeps reading the stream while it works and reconnects by itself if the stream drops.
- **When a machine's server is stopped, `s` now starts it.** The row reads `SERVER STOPPED` instead of `STAGE STOPPED`, and `s` no longer fails with "managed by backlot-server".

## 0.6.3 — 2026-12-02

### Added

- **The supervisor now reviews every delivery the director accepts.** In a studio with a supervisor, an accepted delivery waits for a read-only review by the supervisor, in a fresh session, before it is merged or the task closes. To send the work back, the supervisor must show evidence, such as a failing command, a reproduction or a broken acceptance line; notes without evidence never block. If the director disagrees, it can dispute once, and you decide on a card: apply overrules the supervisor, cancel sends the work back. If the review cannot run, the accept goes through with a quiet `supervision skipped` notice. Only deliveries accepted after you upgrade are reviewed. To review fewer, set `review = "high"`, `"requested"` or `"off"` under `[supervisor]`.
- **The supervisor now steps in when a task is in trouble.** In a studio with a supervisor, when the director sends a delivery back for rework, or an actor or the director gets stuck (stalled, looping or making no progress), backlot asks the supervisor automatically. It writes down the task, the commits, the review or the stuck screen, and the supervisor's advice goes to the role doing the work; for an actor, the director gets a copy. backlot asks at most once per round or stall, never twice while an answer is still owed, and at most three times per task (or for the director). The question closes by itself if the task finishes first.
- **A studio you keep open no longer fills the Hollywood dock.** Tell Hollywood to keep it for now, or press `q` on its `READY` row: the row goes away, the studio stays in the studios list marked `held`, and `READY` comes back once the studio has new work and finishes it. Telling Hollywood to finish a studio now gives you a card to apply.

### Fixed

- **The "Agent skill out of date" notice no longer comes back after you install.** On a machine that runs `backlot server`, a new version did not refresh the agent skill copies when it started, as a stage does, so every agent read out of date after an upgrade. The notice's install did work, but the server re-checked only every ten minutes, so the notice kept returning. The server now refreshes the copies when it starts and re-checks as soon as an install changes them.

## 0.6.2 — 2026-12-01

### Fixed

- **An agy role waiting on its own background task reads working, not idle.** agy ends a turn while a command it started in the background (its footer shows `1 task(s)`) keeps running. The Lot and the Call Sheet now show the role as working, as hc-tui does, instead of idle, and it is not nudged while it waits. Devin is treated the same way.
- **`server adopt` brings your approved repository notes along.** It moved the studios, Hollywood, the archive and the config, but left `repo-notes/` behind, so the server would have started without the notes you approved. It also left the account quota stalls (`accounts.json`), the machine version stamps (`machines/`) and the live role states (`live.json`) behind; without the last one, Hollywood and the roles would have stopped seeing who is working. All four now move with the rest.

## 0.6.1 — 2026-12-01

### Fixed

- **`server adopt` keeps your TUI preferences and a machine's studios.** It used to treat every folder beside the core folders as an old core, so a real adopt would have archived `client-shell` (the TUI's per-connection preferences) and, on a machine, `remote/` (machine studios and their `backlot`). Both are now left alone. A `--dry-run` also shows the plan while a stage is running, noting that the real adopt needs `--stop-stages`, instead of refusing.

## 0.6.0 — 2026-12-01

### Added

- **Machine studios: a dropped line pauses instead of failing (B4 slice 9).** When the line between the hub and a machine drops, that machine's studios pause:
  - Their roles show `paused` and how long the line has been down. None is marked lost, restarted, nudged or reported stalled, and their idle clocks start again from the reconnect.
  - Messages to them wait and are delivered once, in order, after the reconnect and the version check.
  - A role command made during the outage exits with code 75 and is recorded once when the line returns.
  - After 60 s the studio shows one informational `machine line down` notice, cleared on reconnect.
  With this slice, machine studios (B4) are complete. See [docs/studio/server.md](docs/studio/server.md).

## 0.5.8 — 2026-12-01

### Changed

- **A role connecting to a new server asks once with a card.** Instead of refusing `ssh`, `scp`, or remote `rsync` outright, the first connection to an unapproved host (or `backlot ask --remote <host>`) raises a one-time connection card for that role and host. Approving it remembers the host grant for that role and later actors cast to the same candidate; SSH tunnels, port forwarding, `ProxyCommand`, alternate `-F` configs, background control masters, and an `rsync -e` that is not plain `ssh` stay refused even with the grant, and recorded or displayed commands mask passwords, tokens, secret env vars, and URL credentials with `***`.

## 0.5.7 — 2026-12-01

### Added

- **Machine studios, in progress (B4 slice 8).** The `backlot` on a machine is now the hub's own build, checked and installed by the person:
  - One binary per machine, at `<machine state>/backlot/remote/bin/backlot`. A machine studio cannot be named `bin`.
  - `studio new --machine` (also `--dry-run` and `--interactive`) refuses when that binary is missing or its `backlot --version` line differs from the hub's, naming both versions and the fix.
  - `backlot machine install <machine>`, or `studio new --machine <m> --install`, installs it. A machine with the hub's OS and architecture gets the hub's own executable, checked by hash and version before it replaces the old one. A different machine gets the matching release, which needs a release build on the hub. Installing is the person's command; roles and Hollywood cannot run it.
  - The stage launches no role on a machine whose binary does not match. The studio shows one attention naming the versions and `backlot machine install <machine>`, and it clears on the next match.
  See [docs/studio/server.md](docs/studio/server.md).

### Fixed

- **Two agy roles in one folder no longer swap status, permissions or conversations.** A studio's producer and writer share the bound repository folder, so launching one used to overwrite `.agents/hooks.json` with its own `--file` (routing the other role's hook signals into the wrong file until it appeared `idle` mid-turn) and overwrite `.agy-settings.json` (clobbering a readonly writer's deny rules with a standard producer's, or vice versa). Each agy launch now passes `BACKLOT_SIGNALS_FILE` in its environment while writing a role-independent `.agents/hooks.json` with no `--file` (falling back to `--file` when the env is unset), writes per-role `.agy-settings.<role>.json` excluded under `.agy-settings*.json`, and ensures shared-folder session discovery skips any conversation already recorded by another role.

## 0.5.6 — 2026-12-01

### Added

- **Hollywood's questions stand out, and every compose line wraps.** When Hollywood needs your decision or action, its report is a question (`hollywood report --ask`): the Call Sheet leads its waiting list with `? ASKS hollywood`, the talk line carries a `?` chip and the reader says `QUESTION`, until you reply. The Call Sheet's tell line, the Lot's `tell producer` line and the reader's compose line now wrap over up to five rows instead of scrolling sideways, never splitting a wide character; Alt+Enter, Ctrl+J or Shift+Enter (where the terminal reports it) insert a newline, and Enter sends the message with its line breaks.
- **A studio over repositories in several places, built from one card.** `studio new` and Hollywood's `studio-new` card take `--member [<name>=]<path>[#<ref>]` (an existing repository at a branch, commit or freshly fetched `origin/<branch>`) and `--new-repo <name>[#<branch>]` (a new empty repository), repeatable. Applying the card builds the workspace under the studio's own directory: each member is a detached worktree, so your checkouts and branches stay as they were, and any failure undoes everything it built. `--dry-run` and the card show one plan line per member. Hollywood no longer asks you to run shell commands to prepare repositories. `studio delete` removes clean member worktrees and keeps (and names) dirty ones. Not yet with `--machine`. See [docs/studio/guide.md](docs/studio/guide.md#what-you-need).
- **Machine studios, in progress (B4 slice 7).** A role running on another machine is now guarded like a local one:
  - The hub writes the studio's guard policy (push rules, members, permits, read-only and audit tasks, the work area) to the machine at launch and whenever it changes. It holds no tokens or message text.
  - Without a readable policy, the machine role's outward and policy-gated commands are refused with a clear line; reading and local work still run.
  - Refusals are recorded on the hub without the command ever waiting for it.
  - The role uses the machine's own `PATH`, tools and `[runner_env]`, not the hub's.
  - `ask --run` works from a machine role: the card is recorded on the hub, and the approved command runs on the machine, in the role's work area.
  See [docs/studio/server.md](docs/studio/server.md).

### Fixed

- **`deliver` works in a workspace studio again.** Delivering commits in a studio over several repositories, with `--commits <member>:A..B` or a bare `A..B`, crashed with `RefCell already borrowed` (since 0.5.2): resolving the range borrowed the git runner twice. It now resolves in the member's work area and records `member:sha..sha` as before.

## 0.5.5 — 2026-12-01

### Fixed

- **An agy role's work area no longer reads dirty.** backlot writes `.agy-settings.json` into every agy work area at launch but never excluded it from git, so `git status` showed it as untracked: a readonly audit stopped on the "dirty" tree and a role asked the person to edit `.git/info/exclude` by hand. The file is now added to the repository's exclude on every launch and resume, including work areas an earlier launch already wrote, unless the repository tracks it.

## 0.5.4 — 2026-12-01

### Added

- **Hollywood studio coaching (Slice 1 + 1b).** The stage now raises `coach` wakeup notices for Hollywood on unverified deliveries (`unverified_delivery`), current-cast rework spirals (`rework_spiral`), and long-open producer asks (`open_producer_ask`, defaulting to 5 minutes and configurable via `[hollywood].open_producer_ask_timeout_s` in the core config, skipping initial `requirement_version == 0` bootstrap asks with no user message yet). Hollywood coaches `producer`, `director`, or `writer` (never actors or the supervisor, refusing closed targets) via `backlot hollywood coach --studio <s> --to <role> --about <seq> --signal <name>`, subject to a 10-minute per-(studio, seat) cooldown, `(to, source_seq)` dedup, Hollywood ledger mirroring, and automatic stale drops in `stale.rs`/`hnotice_stale.rs`. Coaching turns appear in `studio_exchange` (`kind: "coach"`) and Lot talk (`✦ coach → <role>`) without settling awaiting-reply cues, and users can mute or unmute coaching per studio via person-only `backlot studio coach --mute | --unmute [--reason <r>]` ([docs/studio/hollywood.md](docs/studio/hollywood.md#coaching)).
- **Machine studios, in progress (B4 slice 6).** The hub now trusts only role document requests that prove they hold the role's launch token. At launch and resume the stage derives `k = HMAC-SHA256(token, "backlot-role-v1")` and stores only `k` (never the token) in `role-docs.json` (enforced mode `0600`); the role derives `k` from `BACKLOT_ROLE_TOKEN` and signs each `RoleEnvelope` with `HMAC-SHA256(k, canonical(req_id, ts_ms, rid, action_bytes))` over a domain-separated, length-prefixed encoding of `req_id`, `ts_ms`, `rid`, and canonical sorted-key action JSON (via `hmac` and `sha2`). The hub verifies the MAC in constant time before parsing or executing the action, refusing missing or invalid MACs with a uniform ack error and no ledger append without revealing whether the `rid` exists or letting untrusted traffic evict legitimate replay entries. Replay protection retains the 60 s `validate_timestamp` window, bounds handled entries per rid in insertion order (`64` newest stored acks, pruned after 24 h, plus a bounded 120 s active-window id guard), and drops old `rid`s on relaunch. Because `hc-proto` does not expose a document's writer, the per-launch MAC is the proof; pre-slice-6 `role-docs.json` records without `k` are treated as retired until the role is relaunched or resumed through the normal path ([docs/studio/server.md](docs/studio/server.md)).

### Fixed

- **The reader footer says `esc close`.** A read-only view such as a studio's HALTED notice ended its footer with a bare `esc`, which left it unclear how to close it. The footer now reads `esc close` (or `←/→ · esc close` with siblings to step through) whenever the row has room, and falls back to the bare key before dropping any chip.
- **An actor running a long job no longer shows as owing its delivery.** While an actor worked on a long job and reported progress every few minutes, its undelivered task still escalated to `owed` and a NEEDS YOU row, because a progress line never counted for the delivery step. A progress line now counts when the actor was working as it wrote it, or when the note starts with `job:`; a bare line from an actor sitting at its prompt still doesn't. A candidate can also set `long_job = true` in the cast file to wait ten times longer before it is nudged, escalated or marked stalled ([docs/studio/guide.md](docs/studio/guide.md)).

## 0.5.3 — 2026-12-01

### Added

- **Machine studios, in progress (B4 slice 5b).** Every other ledger verb a machine role's prompt tells it to run now travels through its own documents too — except `ask --run`, which slice 7 owns. `design open|write|supplement|note|next|show`, `decide`, `req revise`, `plan request`, `plan publish`, `dispatch`, `halt`, `resume`, `repo-note propose`, `priority`, `correct`, `close`, `reopen`, `attention clear` and `report show` are `RoleAction` variants, built on the machine (each `--file` body read there and capped at 256 KiB; several files travel as a `{name: text}` map) and executed on the hub through the same code path the local verb uses — the extra steps the local CLI runs around the append (a `design write`'s question/checks preflight, `decide`'s recipient expansion and body formatting, a `plan publish`'s or `dispatch`'s file copy) run on the hub, with the identity from the rid record and `by.via: "doc"`. Each file body carries its source basename, so a copy the hub records keeps the name and extension the role chose (`plan publish --file /tmp/acme-v2-plan.md` records `plan/<seq>-plan-acme-v2-plan.md`, not a staged `backlot-req-…txt`): the basename is validated on the role side and again on the hub (a bare leaf, no `/`, no `..`, no control character, at most 200 characters), a `--text`/`--stdin` body stages under the local `backlot-body-…txt` name, and the hub writes it to a fresh mode-0700 temp directory removed on drop. `design show` and `report show` print the hub's answer verbatim. `ask --run` still answers *"… is not available to a machine role yet (B4)"*. A hub studio is unchanged ([docs/studio/server.md](docs/studio/server.md)).

### Changed

- **Read a studio block with ↑/↓, and see what each entry says.** With the Lot focused and the `›` line resting, ↑/↓ walk the block's talk lines (newest first) and then its role rows; ↓ from the newest line returns to the input and Esc returns there from any entry. The selected entry expands in place — a talk line shows its whole text and the body behind it, a role row shows its recent progress notes — and every talk line now carries the sender's mark, a right-aligned age, an ask chip and a report chip.
- **Roles now record what they found and how they will proceed.** `backlot progress --kind finding|decision|milestone` marks a confirmed fact, a settled approach or a reached milestone, and the Lot shows a role's newest five notes under its row with a mark per kind.
- **A talk entry carries the opening of its message.** The summary now includes the first part of each message or report body, so the Lot can show what was done and how, not only the first line. Older clients ignore it, and the first line is left out when it simply repeats the title.

### Fixed

- **Hollywood can read studio artifacts across runners and is pinned on `agy`.** Hollywood's shared pre-allow list now includes `backlot msg show`, `backlot report show`, `backlot scorecard`, and `backlot design show` across `claude`, `cmd`, `cursor`, `cline`, `devin`, and `agy`; `claude` adds `Read(//<base>/studios/**)`, `cursor` and `agy` pass `--add-dir <base>/studios`, `agy` trusts `<base>/studios` under `answer_trust`, seeds `permissions.allow` from the overseer list, and sets `readonly = true` for `READONLY_DENY_PREFIXES`; `hwcli.rs` and `prompts/hollywood-cli.md` include the four read commands and drop the refused `--ask | --note` flags from `backlot tell producer`.
- **The Call Sheet's STUDIOS strip shows every studio it has room for.** A stale scroll could hide the first studios off the left edge behind `‹` while the strip had room to spare on the right; the strip now pulls back left whenever the chips fit. Cycling the Hollywood compose target with ←/→ reveals the targeted studio's chip, opening the dock reveals it too, and clicking `‹` or `›` scrolls one chip.

## 0.5.2 — 2026-12-01

### Added

- **Learning at finish (0.5.x D1).** A studio now keeps what it learned. Before reporting ready the producer writes a short retro — what went well, what cost time, and repo notes worth keeping — recorded with `backlot report --node retro --file <file>`; each proposed repo note (`backlot repo-note propose --id … --text … --why …`) reaches the person through the existing accept/reject flow and accepted notes feed the next studio on the repo. A ready studio with no retro gets the producer one gentle reminder through the ordinary nudge machinery, and it never blocks `studio finish`. `studio finish` also writes a **capability scorecard** computed from the ledger — `scorecard.json` and `scorecard.md` in the studio directory, named in the finish output and kept in the archive — and `backlot scorecard [--studio <id>] [--json]` prints it any time: first-pass accept rate and rework rounds, person interventions (asks, approvals, takeovers, person-only commands), median time to first evidence, guard refusals and permission prompts, tokens/cost per accepted task, and defects found after accept ([docs/studio/metrics.md](docs/studio/metrics.md), [docs/studio/guide.md](docs/studio/guide.md)).
- **Machine studios, in progress (B4 slice 3).** A machine studio's git and work areas now live on its machine. On the first `ensure` the stage finds the machine's state dir with one `machine.exec`, records the studio's base (`<state>/backlot/remote/<studio>/`) on the hub as `studio.worker`, makes a clean clone of `--repo` there once, and lays `work/integration` and `work/<task>` on the machine — every git call (`paths`, `range`, `prune`/`delete`, the work-area liveness probe) runs through `machine.exec{on}`, and a role's `terminal.run` gets the machine work-area path as `cwd`. A machine role's `WorkArea` liveness source is the machine's `git status --porcelain` hash, so a status change alone can clear a stall even with no `.git/index` mtime over the wire. The client gains a typed `machine.exec` (`ExecParams`/`ExecResult`, base64 output decoded, `timed_out`/`truncated` an error). A studio with no machine is unchanged, and its old ledgers replay as before. Files, prompts, hooks, the role CLI and guards on the machine are still to come (B4 slices 4–9) ([docs/studio/server.md](docs/studio/server.md)).

  **Slice 5.** A machine role now writes the ledger through its own documents. At each machine-role launch and resume the stage makes a fresh random token (128 bits, hex), puts it in the role env as `BACKLOT_ROLE_TOKEN`, and keeps only `<rid>` — the first twelve hex characters of `sha256(token)` — in `<studio dir>/role-docs.json` (mode 0600). The role's documents are `bl.r.<rid>` (requests) and `bl.a.<rid>` (answers). A role with a token runs `deliver`, `progress`, `tell`, `ask`, `block`, `review`, `finding`, `task`, `cast`, `report`, `card show`, `status`, `records` and `msg show` by building the same request the verb would execute locally and CAS-appending it to `bl.r.<rid>` on its own core; a body (`--report`/`--file`/`--text`) travels as text, read on the machine and capped at 256 KiB; a timeout says the hub has not answered. The stage drains each issued rid with one `doc.get{on: <machine>}` per role per tick, runs the request as that role (identity from the rid record, `by.via: "doc"`), and writes the answer to `bl.a.<rid>`; a duplicate id is answered again but never appended twice, an expired one is refused, and only issued rids are read. The deliver/cast gate runs on the hub with `RemoteGit`. The token never appears in the ledger, the summary, `status`, a log line or a document. A notice to a machine role now names the mirror path of the screen or check log it points at, after mirroring that file. A hub role is unchanged: no token, a local append, no `doc.*` traffic. The trust rules, guards on the machine and installing `backlot` there are still to come (B4 slices 6–9) ([docs/studio/server.md](docs/studio/server.md)).

  **Slice 4.** A machine role's files now live on its machine. Its dir is `<base>/roles/<role>/`, and its prompt (first line naming the machine path), hook settings, `signals.jsonl`, runner prep (`agy`, `cmd`, `cline`, `devin`, `cursor`) and guard shims/hooks are all written there through `file.write{on}`; `create_dir_all` is `machine.exec mkdir -p` and an executable is `file.write` then `machine.exec chmod 0755`. The shims and hook commands name the machine's `<base>/bin/backlot` (installed in slice 8). A read-only studio mirror at `<base>/studio/` holds only the studio files a machine role is pointed at — the prompt's requirement/design/acceptance fields, a delivered message or report, the digest, the prompt-changed notice — copied before the role is told to read them; the hub stays the source of truth. A machine role's `signals.jsonl` is read with `machine.exec tail -c 16384`, keeping the hub's byte window (missing is empty; a timed-out read keeps the last tail). The clone source is now resolved on the hub — a URL as given, a hub repo's `remote.origin.url`, a repo without an origin refused — and an existing clone is reused only when it is a repository's own top level (`rev-parse --show-toplevel`). The client gains typed `file.read`/`file.write`. The role CLI and guards on the machine, and installing `backlot` there, are still to come (B4 slices 5–9) ([docs/studio/server.md](docs/studio/server.md)).

### Changed

- **The producer chooses the studio kind without asking.** The producer records the kind itself (`studio kind --kind <k> --reason <why>`) and names it in one line of its next briefing; it no longer stops to ask the person to confirm, also when a revised requirement fits another kind. Likewise it no longer asks "start in this direction?" before dispatching an investigation or a plan of three tasks or more: it briefs the plan as it dispatches, and asks first only for what is the person's to give (data or account access, money, an outward action, a scope the requirement left open). The ledger no longer requires a producer's `studio.kind` reason to cite `Binding: #<seq>`. The person can still change the kind any time, and the New Studio dialog's default now reads `let the producer choose` ([docs/studio/usage.md](docs/studio/usage.md)).

### Fixed

- **`studio cast set` can seat, tune and remove a supervisor.** Adding a `[supervisor]` section to a running studio's cast was refused with "nothing changes", and so were removing it and changing its `consult_cap`: the diff dropped its own supervisor rows. The dry run now names the change (`supervisor none → devin · …`, `supervisor.consult_cap none → 2`) and `set` records it ([docs/studio/guide.md](docs/studio/guide.md#changing-a-studio-after-it-starts)).

## 0.5.1 — 2026-11-30

### Fixed

- **A resumed role learns that its prompt changed.** `backlot restart --person <role>` without `--fresh` resumes the recorded session, and the stage used to skip the role's prompt entirely — so after an upgrade a resumed producer or director kept working from the old prompt (0.5.0's report shape and milestone briefs never reached it) and the only way to load the new one was `--fresh`, which throws the conversation away. Every resume now renders the role's prompt afresh, compares its hash with the role's last recorded start/resume hash, and — when they differ or none is recorded — queues one notice naming the version and the rendered prompt file, delivered through the ordinary path only when the role is idle and never over a prompt or a dialog. The hash is recorded on `role.resumed` (`prompt_hash`, optional) so an unchanged prompt sends nothing and the same prompt never repeats; older ledgers replay and upgrade unchanged. Hollywood keeps its own lifecycle and prompt, unaffected.

## 0.5.0 — 2026-11-30

### Added

- **Machine studios, in progress (B4 slice 2).** `backlot studio new --machine host-b …` records the machine on `studio.created` and carries it through the reduced config, `backlot status` and the summary; a machine studio's role terminals launch there (`terminal.run{on: "host-b"}`) and are recorded and addressed by their machine-qualified address (`host-b/t7`) for reads, sends, keys, labels, kills and removals. A studio with no machine is unchanged. Git, work areas, files, hooks, the role CLI and guards on the machine are not wired yet (B4 slices 3–8); work areas stay on the hub for now ([docs/studio/server.md](docs/studio/server.md)).
- **Studio kinds reach hc-tui and the server.** `studio new --kind` and `studio kind --kind <k> --reason <r>` now travel over `--server` (the hub applies the host's own role and reason rules, so the producer still cites `Binding: #<seq>`), the New Studio dialog's step 2 gains a **Kind** field (`let the producer propose` by default, `fix`, `feature`, `investigate`, `review` — `space` opens the list, `←`/`→` cycle, a click opens it, never remembered), and a studio with a kind shows a short tag (`fix`, `feat`, `inv`, `rev`) beside its title in the STUDIOS strip, the expanded Call Sheet frames and the Lot row, dropping first at narrow widths.
- **The producer now hears every review verdict.** A director-recorded review queues a factual `verdict` notice for the producer with the task, delivery, conclusion, commit range, report/findings paths and accepted count; a producer's own light-path review stays quiet, and the rework-cap crossing keeps only its existing `at-cap` notice; same-review notices dedup by label, and a crash-safe `verdict-horizon` file keeps pre-upgrade reviews from flooding the producer.
- **Supervisor phase 1: the seat and consult.** Studios can cast an optional Supervising Producer (`[supervisor]`, badge Ⓢ) that fixed roles, actors and the person consult on hard problems; the stage seats it only while an answer is owed, caps actor consults per task, copies actor consults to the director, resumes the supervisor's session across consults, and shows the role in status, the panel, the New Studio dialog and the guides.
- **Tell Hollywood which studio you mean.** The Call Sheet's compose line now has a target: `✦ hollywood` for a general line, or a studio picked from the STUDIOS strip (`←`/`→` on an empty line, a digit, or a click). A scoped line is sent as `backlot tell hollywood --about <studio>` and reaches Hollywood prefixed `[<studio>]`.
- **New Studio step 3 picks the runner, then the model.** `space` or a click on RUNNER opens the installed runners, and choosing one goes straight to that runner's model list.
- **Role-scoped path permits.** `backlot permit grant --person <role> --path <abs-path> --reason <r>` lets the person hand one role a checkout outside its ordinary work area; guarded git commands may work there until revocation, and Claude, Command Code, cursor and cline receive the path in their native permission settings.

### Changed

- **One report shape from actor to you, and direction before heavy work.** Actor delivery reports, the director's reports and the producer's briefings now carry the same shape: the outcome, what was done and where, how and why, the evidence (for a bug fix, a test that failed before the fix), what is open (corrections included), what needs you with a recommendation, and what is next. The director checks a delivery report's claims against the diff and the check runs before repeating them, and task briefs ask for a fail-before test on bug fixes. Without a signed opening design, the producer now asks you before dispatching a plan of more than three tasks or an investigation, with its recommendation; smaller plans go straight and the briefing follows. The supervisor's questions lead with a recommendation too.
- **Actors on `permission_profile = "worktree"` run their runner's auto-approve mode inside their own worktree.** `cmd` writes `permissions.defaultMode = "acceptEdits"` so its edit tools stay bounded to the worktree, the studio directory and its scratch directory, and pre-allows the build and test runners (`node`, `npm`, `npx`, `pnpm`, `yarn`, `cargo`, `make`, `pytest`, `uv`, `go`, `python`, `python3`) — the live prompts came from those scripts. `devin`, `agy`, `cline`, `codex` and `opencode` stay identical to `standard`: `devin`/`agy`/`cline` already auto-approve, and a `codex` `-a never` mode needs a writable studio root and is not verified, while `cursor` has no safe workspace-confining mode. Shell commands are not path-confined; backlot's guard shims remain the boundary for outward pushes, `gh` writes, `ssh`/`scp`/`rsync`, `hc` control, sockets and `git` outside the work area. `studio new --dry-run` no longer prints the "identical to standard" note for `cmd` ([docs/studio/runners.md](docs/studio/runners.md)).
- **A released writer resumes its recorded session on a replan.** When a `plan request` brings the writer back and its recorded identity (runner, model, effort, profile) is unchanged, the stage resumes the session it closed with, the same way the supervisor resumes a consult; a recast identity still starts fresh.
- **The producer briefs you along the way, and every question comes with a recommendation.** The producer used to report only at the `integration` node and otherwise sent bookkeeping ("recorded AD-4, asked the director to resume t1") or bare options. It now briefs you at each milestone — plan published, a director report or review verdict, a blocked task, a change of direction — with what is now known (findings with their numbers), what it means in its judgment, and what happens next, keeping bookkeeping to one closing line. A question to you from the producer, director or writer leads with the asker's recommendation and says what each option costs and gives; the director's reports and blocked reviews open with findings and its judgment so the producer can brief from them. Running roles pick this up when they restart.

### Fixed

- **`backlot server run|start|stop|adopt|service` now reach the studio CLI.** The `backlot` binary handed only a fixed list of verbs to the studio layer, and `server` was missing, so every server command failed with "unexpected argument 'server'".
- **A role waiting on your answer no longer gets nudged or flagged for the same blocked step.** An owed step is held while its owner has an open ask sent after the step came due — and a director's step while the producer has one — any already-open `owed` attention clears as `waiting on the user`, `status` and the panel name the ask being waited on, the nudge clock restarts when you answer, and a bare `role.progress` no longer counts as that answer.
- **`--remote <host>` read commands now read the remote host.** `studio list`, `status`, `records`, `msg show` and `studio cast show` run through the remote core instead of scanning a same-named local state directory, unsupported `--remote` commands say to run on the host or use `--server`, and `studio delete --remote` keeps its remote output and failure text (#264).
- **Usage meters are no longer mistaken for rate limits, and relative reset windows no longer slide.** A meter below 100% is informational, a 100% meter parses its full compound reset, repeat relative-reset reads stay one attention/screen episode inside tolerance, and only a genuinely later reset or changed account supersedes it.
- **Throwaway git repositories under the system temp dir no longer hit work-area containment.** The exemption applies only when the effective cwd and the resolved git common dir are both under the resolved `$TMPDIR` (or `/tmp`); linked temp worktrees backed elsewhere remain refused. `git reflog` and `git reflog show` are now read-only, while `expire` and `delete` stay writes.

## 0.4.36 — 2026-11-28

### Added

- **Provably read-only shell commands pass without asking.** backlot now proves narrow read-only command lines, lets hook-capable runners allow them before a prompt, auto-answers them on other runners, and shows the recent auto-allows with `backlot permit log --role <role>`.

## 0.4.35 — 2026-11-28

### Added

- **Remembered permission grants.** You can now allow a narrow permission-prompt command once, for a role, or for the studio; backlot writes active grants to the runner's native permission rules, safely auto-answers later covered prompts, and lists or revokes grants with `backlot permit`.

### Changed

- **`rg` is no longer pre-allowed in the runners' native permission lists.** A native prefix rule cannot exclude `rg --pre`, which runs a program. Plain `rg` stays covered by backlot's auto-answer, which checks every argument; a runner without one asks once more.

## 0.4.34 — 2026-11-28

### Added

- **backlot now keeps the agent skill in step on every machine.** Each stage publishes whether the copies it can see are current, stale, missing, foreign or absent; the machines tree marks that state, one notice offers Enter to install missing or stale copies and `d` to dismiss it until the machine's backlot version changes, and Settings gains an **agent skill** section for machine-by-machine install, uninstall and confirmed replacement of foreign copies ([docs/studio/guide.md](docs/studio/guide.md), [docs/studio/panel.md](docs/studio/panel.md), [docs/studio/requests.md](docs/studio/requests.md)).

## 0.4.33 — 2026-11-28

### Changed

- The agent skill tells a studio role or Hollywood that it is not the person: it keeps to its role prompt, since backlot refuses `--as user` from a role terminal.

## 0.4.32 — 2026-11-28

### Added

- **Your coding agent can drive your studios.** backlot now ships a skill that Claude Code, Codex, Cursor, Devin, Command Code, OpenCode, Gemini CLI and the rest can read; one command installs it wherever it finds an agent and keeps those copies current when backlot updates. An agent records which one acted, so the ledger and the panel say `user (via claude-code)`.

### Changed

- The README and a new project page at https://followcat.github.io/backlot/ show the current release, with new screenshots and animations.

## 0.4.31 — 2026-11-28

### Fixed

- **A Cursor role's session is no longer lost when Cursor starts quickly.** If Cursor wrote its chat before the stage recorded the role as started, the stage took that chat for an old one and never recorded the session, so the role could not be resumed in it. For Cursor, the stage now looks back to when the role's terminal was created.

## 0.4.30 — 2026-11-28

### Added

- **A new question from a studio now raises a desktop notification.** In studio mode your terminal tells you when a role asks you something or a card is waiting for you — once per item, never for what was already open when you started, and never when you answer one. It is on by default and turns off with `[studio] notify_asks = false` ([docs/studio/panel.md](docs/studio/panel.md)).
- **Every role is now told which actions are yours alone.** The producer, director and writer prompts list the commands only you may run — applying a card, changing the cast, signing off the design, protected or new-remote pushes and the like — and ask them to prepare what they can and tell you instead of stalling.

### Changed

- **The producer no longer sends questions to itself.** `backlot ask` from the producer is refused with a hint to use `backlot tell user --file <file> --ask`, and the producer now prints the decision it needs and a copyable answer in its own terminal alongside the ledger question. Decisions you make in its terminal are recorded at once with `backlot decide`.

### Fixed

- **`backlot task new --readonly` now explains itself.** Instead of "unexpected argument", it says `--readonly` is set when casting and that `--kind audit` makes the audit task.

## 0.4.29 — 2026-11-28

### Changed

- The Call Sheet compose line always shows whether Enter tells Hollywood or replies to a studio role, and a reply target no longer sticks after you leave Compose, close the sheet, or the question is answered elsewhere; sent replies appear in the sheet's history.
- **Closed roles fold into one line in the Cast; click it to pick one to reopen.** Clicking a closed role no longer shows a disconnected-terminal error.

## 0.4.28 — 2026-11-28

### Changed

- **The New Studio dialog can create a studio on this machine again: since 0.4.25 its check failed with a TOML parse error.** A failed check now shows its reason.
- **The studio you are in stands out in the Lot with a marquee of bulbs, and the machine it runs on is marked in the sidebar.** Its resting frame glows warmer with accent bulbs along the top and bottom borders while keeping the heavier frames for selected and entered focus, and the sidebar highlights its hosting machine with a star; `--plain` and `[theme] source = "herdr"` stay unchanged ([docs/studio/panel.md](docs/studio/panel.md), [docs/studio/guide.md](docs/studio/guide.md)).

## 0.4.27 — 2026-11-27

### Changed

- **The Lot, the top bar, the modebar and the sidebar take on *Babylon*'s gilded style.** A studio's frame gets heavier as you select it and enter it, finished studios end on `THE END`, and the top pill turns red with a `◉` while something is blocking.
- **Studio dialogs, notices, the New Studio wizard, and the opening card now wear *Babylon*'s gilded frames.** Destructive confirms are framed in red with a `◉`, the button Enter runs is wrapped in `‹ ›`, finishing a studio shows a `THE END` notice, and an empty Lot shows a small plaque with the keys to start one; `--plain` and `[theme] source = "herdr"` keep rounded frames ([docs/studio/panel.md](docs/studio/panel.md), [docs/studio/guide.md](docs/studio/guide.md), [docs/theme.md](docs/theme.md)).
- **The design Reader looks like a silent-film title card: a stepped gilt frame, centred section banners and a gold bar beside questions and quotes, with the same reading width as before.** A finished studio's Sheet ends with `THE END`.

## 0.4.26 — 2026-11-27

### Changed

- **backlot's own theme now follows the film *Babylon*: black lacquer, rose velvet and brass, with a matching light theme (`backlot-day`).** The old midnight blue look stays selectable as `backlot-midnight`, `babylon` and `babylon-day` resolve as aliases, and `auto_switch = true` pairs `backlot` with `backlot-day`.
- **The Hollywood dock has a gilded frame in the style of the film *Babylon*: each zone has its own dividing line, the block has a clear edge against the terminal and the Lot, and a row of marquee bulbs closes it at the bottom.** It costs no extra rows on a short terminal. On items waiting for you, action chips put keys first and wrap the action that Enter runs in `‹ ›` (`‹ y allow ›`, `d deny`).

## 0.4.25 — 2026-11-27

### Added

- **You or any role can stop a studio from starting new work with `backlot halt --reason <text>`.** Work already running carries on: deliveries, reviews, tells and questions still go through, and nothing is killed. Only you, the producer or the director can lift it with `backlot resume`. A halted studio shows a red `! HALTED` row on the Call Sheet, and Enter shows who stopped it and why. `backlot status`, the `backlot/1` summary and `backlot metrics` show it too. Two quiet alerts reach the director or producer, never you:

### Changed

- **Actors on the `worktree` profile ask their director less often (`cmd`, `cursor`, `claude`).** Checking disk space or the CPU count (`which`, `nproc`, `df`, `free`, `test`, `ps`, `tail`), changing into their own worktree by its full path, `git -C <own worktree>` reads and, on `cmd`, reading its own scratch files no longer need an approval. Each part of a compound command is checked on its own, so `cd <worktree> && curl …` still asks. Network access, installs, paid compute and other directories still ask. `standard` and `readonly` are unchanged. `devin`, `agy`, `cline`, `codex` and `opencode` treat `worktree` the same as `standard`, and `backlot studio new --dry-run` now says so.

### Fixed

- **The 0.4.24 binaries report a `-dirty` build id.** `Cargo.lock` was missing a dependency that 0.4.24 added, so the release build updated it and marked the tree dirty. The binaries are otherwise correct. The lockfile is fixed, and CI and release builds now refuse an out-of-date lockfile.

## 0.4.24 — 2026-11-27

### Added

- **Checks are proposed at the opening and switched on when you sign.** In the buildability step the director proposes the repo's real test or lint commands (`design write --slot buildability --checks-file <toml>`). Each one first runs once in the director's own worktree, under its guard and without credentials or proxies; a failing one is refused. On the Call Sheet the design shows `+N checks`, and signing (`a`) shows every command in full and lets you sign with the checks, sign without them, or cancel.
- **A check can require its output, so "scanned 0 files" is not a pass.** `expect = "<regex>"` (and `min_matches`) on a check makes a run that exits 0 without the expected output fail, and a failing check blocks accepting the delivery. `backlot studio check add` and `remove` let you manage checks on a running studio.
- **A director can ask for a read-only audit by someone who didn't build the work.** `backlot task new --kind audit` and `backlot cast --readonly` give an actor a seat that reads the code but cannot change it: git writes are refused, its file-edit tools are off, and its delivery must leave the worktree untouched, with the report passed on stdin (`backlot deliver --report - <<'EOF'`). The audit task gets only the diff, the acceptance criteria and the design sections to check against, not the build discussion. It is never merged; the director records the defects it confirms as findings. Directors are told to use it at integration points, for risky deliveries and after a send-back, not for every task.

## 0.4.23 — 2026-11-27

### Added

- **`backlot metrics` and `backlot digest` show how a studio is doing, from its ledger alone.** `metrics` lists first-delivery pass rate, send-backs, what waited on you and for how long, rate-limit windows, approvals and refusals, Hollywood notices, and review and task times, per studio or for all (`--json` for scripts). `digest` is a daily report: what finished, was sent back, is blocked or waits on you, plus a table from each design section to its task, commits, checks and verdict. Neither command uses a model or writes anything (`docs/studio/metrics.md`).
- **A decision reaches every role that needs it.** The director (or producer, or you) records a cross-task ruling once with `backlot decide --id AD-<n> --file <path>`, optionally `--notify active-actors` or named roles, and `--supersedes` an older one. Each role gets it like a tell. `decisions/current.md` lists the current decisions with their ledger number and keeps superseded ones as history; the Reader and wherdr can open it.
- **Notes about a repository carry over to the next studio on it.** When a director, producer or Hollywood finds a trap in a repo's environment (a path, a proxy, a slow test), it proposes a repo note. You see it as a card and apply it with `a`. Applied notes are kept on this machine only, never in the repo, and the next studio's director and writer are told to read them. Text that looks like a secret is refused. `backlot repo-note show` and `remove` let you look at or drop them.
- **Shorter, clearer task briefs.** The director and writer prompts now use a six-item brief (goal, scope, decided contracts, no-gos, what's open, checks), try one canary task before fanning out near-identical ones, and start the design with an architecture spine (`AD-1..k`). Actors can add a short "Decisions / Discoveries for siblings" section to their report. Roles pick this up when they next start.

### Fixed

- agy's sign-in page, a Command Code file or folder permission and your own unsent draft no longer show as waiting on you.

## 0.4.22 — 2026-11-27

### Changed

- **One way to move focus around the client.** `Alt+L` enters the current studio in the Lot on the row that needs you (a prompt, an open ask, a card), and a second `Alt+L` starts a tell. `Esc` steps back out one level at a time. `Ctrl+B t` and `Ctrl+B a` focus the machines tree and the Cast (`[keys] focus_tree` / `focus_cast`). Switching studios or roles keeps the focus where it was. Only the focused area has the accent frame, and the bottom bar says where focus is (`FOCUS: lot › acme-shop › producer`). Dialogs use the same Tab, arrows and Esc. `Ctrl+G` works only in the terminal.
- **Telling a role from the Lot.** `t`, `r` or `i` on a row starts a tell addressed to that role without typing `/tell`. Under what you sent, the Lot shows whether it is sending, queued and why (busy, out of quota, the stage is stopped), delivered, or being worked on.
- A single click on a role in the Lot, while the terminal has focus, shows that role's terminal and leaves the Lot focused on the row.

### Fixed

- **A role whose turn you interrupted shows as idle instead of working.** Claude Code's `Interrupted` line ends the turn, and a working signal older than a few seconds gives way when hc and the screen both say the role is idle. A blocked role still shows blocked.
- Hollywood can withdraw an out-of-date card, and preview a cast change with `backlot studio cast set --dry-run`, without a permission prompt. Its prompt says when to withdraw a card instead of proposing a second one.
- A rate limit raises one notice per reset window instead of one per hit. A hit with a later reset replaces it with one for the next window.
- Permission prompts the director is handling no longer count as waiting on you or wake Hollywood. They come to you when the director is rate limited, stalled or gone, or hasn't answered within 10 minutes, and the notice says how long the prompt waited and why. An agent error the director is handling counts the same way.

## 0.4.21 — 2026-11-27

### Added

- **Read one studio message by ledger `seq` (`backlot msg show`) and cite `#<seq>` in role prompts (`backlot-stage`, docs).** Added the read-only `backlot msg show <seq> [--json]` command (accepting `<seq>` or `#<seq>`, strictly scoped to the caller's own studio) to print sender, recipient, UTC timestamp, kind (`tell`, `ask` with its resolving `answer`, `design note`, `supplement`, `design proposal`/`buildability`/`summary`/`sign-off`, `report`, `finding`), and full body under strict studio-path containment; added `backlot msg show` to the shared `READ_ONLY` runner allowlist (`claude`, `cursor`, `cmd`, `cline`, `devin`); updated `director.md`, `actor.md`, `producer.md`, and `writer.md` (keeping gate-off and `{#design_gate}` sections consistent) to cite binding messages as `Binding: #<seq> (<one-line what>)` instead of retelling them and to open cited `#<seq>` entries before acting; and updated `docs/studio/{design,guide,runners}.md`.
- **`backlot status` shows which roles share an account.** Each role's account (`claude:default`, a config directory's tag, an API-key login) is derived from its runner settings without reading any credentials. `status` lists the roles per account with the last quota stall and its reset; `status --all --json` and the summary carry the same for the Lot and wherdr.

### Changed

- The Call Sheet lists what waits on you first and opens up only the part you tab to; the studio frames show when you tab to them (`Title → WAITING → HOLLYWOOD → STUDIOS → Hints → ▀▀`, unfocused zones held to one line per item, no top perforation or external drop shadow, and bucketed Lot-matching title counts).
- **Unfold idle roles in studio blocks, make studio names stand out with current capsules, add `Tab` section navigation, mark the selected machine, and restore Cast model lines (`hc-tui`).** Expanded studio blocks always render every live, standby, lost, and waiting role individually without folding calm seats behind a summary line; studio names across the dock draw in bold `palette.text`, the current studio sits in a 1-cell-padded `elevation.raised_row` capsule (falling back to bold + reverse on 16-color terminals) matching the top bar header beside a bold `palette.text` cast header, and a blank row separates blocks and compact-row groups when height allows (dropping first under height pressure); pressing `Tab` / `Shift+Tab` in the focused dock jumps by section (`header` → `people` → `tasks` → `exchange` → `›`) across studios (advertised in footer hints and `?` help) while keeping `Tab` `/verb` completion in compose; the left machines tree quietly marks the Lot-selected studio's endpoint and server row with an accent `▎` left bar while focused; and the left Cast displays an indented `runner · model · effort` line under each in-use role (keeping the focused role's line longest under height pressure and keeping closed roles on one line) (`docs/studio/panel.md`, `docs/keys.md`).
- Test fixtures and docs use neutral names only.
- **Eliminated `role.refused` and `outward action` noise on benign read-only probes (`backlot-stage`).** Allowed non-repo `git` metadata queries (`--version`, `-v`, `version`, `--help`, `-h`, `help`), layout-only `git rev-parse` probes (`--show-toplevel`, `--git-dir`, `--git-common-dir`, `--is-inside-work-tree`, `--is-bare-repository`, `--show-prefix`, etc. without outside-reach options), read-only `git` queries across a studio's own `work/*` worktrees, bound repo, and workspace members (with `GIT_OPTIONAL_LOCKS=0` outside a role's own worktree), and read-only `gh` commands (`--help`/`-h`, `repo view|list`, `issue view|list|status`, `release view|list`, `gist view|list`, `pr view|list|status|diff|checks`), while narrowing `runners::agy::DENY_PREFIXES` to `gh api` plus write-specific `gh repo`/`gh release`/`gh issue` prefixes for defence in depth. Suppressed `role.refused` and `outward action` ledger events on evidence-backed read-only `git` probe refusals (`git path outside work area` without explicit outside-reach flags and config-override rules for `alias.*`, `core.fsmonitor`, `core.hooksPath`, `submodule.recurse`), keeping `git hooksPath tampered` and `unknown git global option` recorded while tracking suppressed counts in `<studio>/suppressed-probes` (`stage.log`) and keeping writes, pushes, merges, comments, and explicit outside-reaches refused and recorded (`docs/studio/design.md`, `docs/studio/ledger.md`, `docs/studio/limits.md`).

### Fixed

- Cards and other items that wait on you are always listed on their own Call Sheet rows instead of being folded behind a studio's `READY` row.
- Retarget the main pane (and studio role cursor / remembered member) to a role's new live terminal when the role resumes, restarts, recasts, or reopens from a finished terminal, while preserving keyboard focus and leaving non-resumed finished terminals alone.
- The update check no longer reports a freshly installed binary as unreadable when it is still open for writing for a moment.
- **Drop queued mail targeting permanently closed task actors (`actor_closed`) and surface drop reasons (`backlot-model`, `backlot-stage`, `hc-tui`).** `deliver` now drops undelivered `message.queued` items addressed to an `actor-<task>-c<n>` whose session has closed for good (finished, closed, or exited with no resume and no live terminal for that actor id) via `message.dropped` with `reason: "actor_closed"` instead of retrying forever, cleaning old ledgers on the next stage pass without rewriting history. Fixed-role mail (`producer`, `director`, `writer`) and mail for paused, recovering, reopened, restarting, or still-live actors are preserved, and dropped user-facing messages remain visible with `dropped_reason` in `backlot status`, `StudioExchange`, Lot Dock, and Reader metadata while no longer counting as pending (`docs/studio/ledger.md`).
- **A quota stall shows its real reset time.** A weekly or 5-hour limit showed a reset at most an hour away, because the display used the stage's hourly retry pace. `backlot status`, the director's notice and auto-continue now use the reset time the runner printed.

## 0.4.20 — 2026-11-27

### Added

- **Call Sheet `DECISION` item, Lot Pill `?N` asks bucket, and Lot Dock opening-design UI (`hc-tui`).** Surfaced `StudioSummary.design` when `waiting_user` as `Wait::Decision` in the Call Sheet (`WaitBucket::Asks` -> warm peach `?N` pill, never `!N` blocking or urgent), displaying studio id, round or `skip suggested`, producer summary, up to 3 `Q1..Q3` questions with recommendations + `section_ref`, and `[o] read` (opening `ReaderKind::Design` on `design/v<N>.md`) / `[r] reply` (`discuss` on `SuggestSkip`) / `[a] sign` (`skip` on `SuggestSkip`) / `[↵] open`; pressing `a` opens the shared confirmation modal naming mode (`sign off` vs `skip`) and frozen file (`design/v<N>-final.md` from `design/v<N>.md`) before sending `backlot design sign [--skip]`. Expanded the Lot Dock block with `◆ design · R<r> · you` (`proposal` / `review` / `summary` / `skip suggested`), question previews, `r`/`o`/`a` keys + focused footer hints, and added the warm-peach `◆R<r> ?` / `◆?` badge to the 16-col collapsed strip (`docs/studio/panel.md`, `docs/studio/hollywood.md`).
- **Opening design CLI workflow, immutable doc storage, `tell producer` sync, and `design sign` guard (`backlot-model`, `backlot-stage`).** Added all seven `backlot design` subcommands (`open`, `write`, `supplement`, `note`, `next`, `sign`, `show` with `--version`/`--round`/`--json`); atomic `PendingFile` and immutable section-file storage under `design/v<rv>/r<round>-<seq>-<slot>.md`, assembled `design/v<rv>.md` with stable `§R<r>.*` anchors, and frozen `design/v<rv>-final.md` snapshots on approval; automatic paired `MessageQueued` + `DesignEntry(UserInput, Tell)` appends when the user runs `tell producer` in `WaitingUser`; `proc_guard` process-tree and `BACKLOT_*` gating for `backlot design sign`; and remote queue actions `design-sign` and `design-start-round` (`ReqAction::DesignSign` / `DesignStartRound`). `design_gate` stays `off` by default everywhere until role prompts land.
- **Two-layer opening design user-input capture and `[design] hook_capture` switch (`backlot-stage`).** When `design_gate = "required"` and `design.phase == "waiting_user"`, `backlot hook` captures non-empty, non-`[backlot]` producer prompts verbatim (for `claude`/`devin` `UserPromptSubmit` and `agy` `PreInvocation` with `lastUserInput` deduplicated on `invocationNum == 0`) into bounded atomic lines under `<studio>/design/.hook-capture.jsonl` without logging prompt text to `signals.jsonl`; the stage ignores tainted terminal writes from stage deliveries/keys/lifecycle actions and ingests untainted captures into `design.entry` (`user_input`, `hook`); and when hook capture is disabled (`[design] hook_capture = false` in `<state>/config.toml` or `~/.config/backlot/config.toml`) or unavailable/unsupported on the runner, untainted producer turns mark a pending note that refuses `backlot design next` until `backlot design note --from user` (or `tell`) lands (`design_gate` stays `off` by default everywhere until role prompts land).
- **Opening design hard gating and lifecycle integration (`validate`, `steps`, `wanted`, `nudge`, `notices`).** When `design_gate = "required"`, `validate` now refuses `task.created`, `task.cast`, `plan.published`, and `dispatch` (`Refusal::DesignNotSigned`) until the current requirement version is signed off (`design.signed`), enforces `--refs` on `design.entry` (`supplement`) to name existing message or design entry `seq`s, and keeps `design_gate = "off"` behavior byte-identical; `next_steps` projects every `DesignPhase` and post-sign derivation/dispatch obligation; `wanted_roles` keeps `writer` live across active design rounds (`waiting_proposal` through `waiting_user`) and post-sign plan derivation; `nudge` skips user-owned design phases (`suggest_skip`, `waiting_user`) while timing role slots; and `notices` / `stale` drive the full `req.version` -> `proposal` -> `buildability` -> `summary` / `supplement` -> `design.signed` (`approved` / `skipped`) flow (`design_gate` remains `off` by default until role prompts land).
- **Opening Design Reader (`ReaderKind::Design`) and `design/` + `plan/` support in `backlot report show` (`backlot-stage`, `hc-tui`).** Extended `hwood_read::report_relpath` to serve `.md` files under `design/` (`design/v<N>.md`, `design/v<N>-final.md`, `design/v<N>/r*.md`) and `plan/` (`plan/*.md`) while preserving traversal, extension, dotfile, and escaping-symlink guards; added `ReaderKind::Design` to the Lot Reader showing `■ DESIGN v<N> · R<r> · <studio>`, semantic phase/round/file context in Row 2, `## R<r>` / `### §R<r>.<W|D|P|U>[+]` / `## Sign-off` anchor parsing outside fenced blocks with `[` / `]` section jumping and live top-border position tracking, `r` inline reply to `producer`, and `a` sign-off confirmation (`backlot design sign [--skip]`) when `WaitingUser` or `SuggestSkip` (omitted on finalized `-final.md` / `Signed` docs) (`docs/studio/panel.md`, `docs/keys.md`, `docs/studio/hollywood.md`).
- **Opening design documentation and capture transparency (`docs/studio/`).** Documented the opening design state machine, immutable section files (`design/v<N>/r*.md`), `design/v<N>.md` / `-final.md` assembly, and two-step unknown-event rollout contract ([docs/studio/design.md](docs/studio/design.md)); complete `design.*` ledger fields ([docs/studio/ledger.md](docs/studio/ledger.md)); user workflow, `design_gate = "off"` opt-out, `[design] hook_capture = false`, and local producer terminal capture boundaries ([docs/studio/guide.md](docs/studio/guide.md)); and `StudioSummary.design` plus `design-sign` / `design-start-round` remote request schemas ([docs/studio/requests.md](docs/studio/requests.md), [docs/studio/panel.md](docs/studio/panel.md), [docs/studio/hollywood.md](docs/studio/hollywood.md)).

### Changed

- **New studios now start with an opening design discussion (`design_gate = "required"` by default).** Newly created studios (`backlot studio new`, the New Studio dialog, remote `studio new`, `hollywood propose studio-new`, and any `cast.toml` or `backlot studio cast set` omitting `design_gate`) now default to `design_gate = "required"`, and the `producer`, `writer`, and `director` role prompts guide Round 1+ technical proposals, buildability reviews, convergence summaries, and user sign-off (`backlot design` / `a` in the TUI / wherdr) before any `plan`, `dispatch`, or `task` runs (`actor.md` and gate-off prompts are unchanged). Existing studios whose ledgers predate `design_gate` stay `off`; to disable the gate for a studio, set `design_gate = "off"` in `cast.toml` or apply it with `backlot studio cast set --file <cast.toml>` (`docs/studio/ledger.md`).

## 0.4.19 — 2026-11-27

### Added

- **Opening design event model, `DesignState`, `design_gate`, and `StudioSummary.design` (`backlot-model`).** Added `design.opened` (`DesignOpened`), `design.entry` (`DesignEntry` with `DesignSlot`, `EntrySource`, and up to 3 `DesignQuestion`s), and `design.signed` (`DesignSigned` with `SignMode`) as known ledger kinds, reduced into `DesignState` / `DesignPhase` (retaining signed versions in `design_history` on `req.version` changes); added `design_gate = "required" | "off"` on `studio.created`, `studio.cast`, and `cast.toml` (defaulting to `off` for existing and new studios until role prompts land); projected active or finalized design state into `StudioSummary.design` (with `waiting_user` for `?N` placement, capped fields, and omitted when inactive); and enforced role and phase validation rules for the new design events (`docs/studio/ledger.md`).

### Changed

- **Redesigned studio-mode layout, status vocabulary, pill bucketing, and opaque studio chrome.** Unified Cast and Lot role rows onto a single shared `InlineState` line (`RoleBadge`, aligned status word, age/detail, and CJK-safe truncation) while moving runner/model/effort metadata to the center studio header (`HeaderKind::Role`) and preserving role-group `├──┤` dividers. Deduplicated live studios from the left `machines` tree (retaining non-studio workspaces, `stage down`, `finished`, `Archived`, single `backlot <v> · ● ok` status, and bottom-left clickable `? keys`), compressed non-current ready/calm/finished/down studios to 1 borderless row and idle/standby roles in the current studio to `CalmSummary` while the sidebar is open, and removed `actors 0/4` and unfocused Lot footer hints (`─` hairline + structured 3-pair hints appear only when focused). Replaced the monolithic red lot pill with a bucketed pill (`✦ <S> · !<B> · ?<A> · <C>c · ✓<R> ready · alt+y` — counting `Wait::Upgrade` in the blocking `!B` bucket, red only when blocking waits exist, clickable buckets jumping directly to matching Call Sheet items, and `Alt+Y` landing on the first blocking wait or `Compose`), and unified all bundled RGB themes in `!plain` / `!source = "herdr"` mode onto opaque `elevation.surface` chrome (`docs/studio/panel.md`, `docs/studio/hollywood.md`, `docs/theme.md`, `docs/parity.md`).

## 0.4.18 — 2026-11-27

### Fixed

- **Studio-role `backlot tell user` question guard, `--note`, and `--ask` CLI pass-through.** Running `backlot tell user` as a studio role (`producer`, `director`, `writer`, `actor-<task>-c<n>`) with `?` or `？` outside inline code spans, fenced code blocks, and URL query strings (`?key=`) now refuses with exit code 2 unless `--ask` or `--note` is given, adds `--note` for plain-info `tell user` messages (mutually exclusive with `--ask`), preserves `--ask` on CLI `tell user` calls so `message.queued` records `purpose = "ask"` and `RoleSummary.asks` surfaces the question, and updates `producer.md`, `director.md`, `writer.md`, `hollywood-cli.md`, and `docs/studio/` (`guide.md`, `ledger.md`, `panel.md`, `design.md`).
- **agy roles no longer stop on the folder-trust dialog in their own work area.** Every agy launch (fresh, `--conversation` resume, Hollywood, replacement, and handoff) now writes the canonical absolute work-area path into `trustedWorkspaces` in the per-session `--settings` file when `[stage] answer_trust` is on (preserving any existing `trustedWorkspaces` entries without duplicating the path and leaving `~/.gemini/antigravity-cli/settings.json` untouched); `[stage] answer_trust = false` omits it (`docs/studio/runners.md`).

## 0.4.17 — 2026-11-27

### Added

- **Forward-compatible read-only unknown ledger events (`EventKind::Unknown`, write guard, stage pause, TUI banner).** Ledgers with valid JSON lines at `v <= LEDGER_VERSION` and an unknown `kind` now load cleanly into `EventKind::Unknown { raw_kind }` (preserving `seq`, `ts_ms`, `by`, counting toward `next_seq`, preserving raw lines byte-for-byte on rewrite or `studio migrate`, and ignoring unknown payloads in state reduction); `store::append_locked` refuses every write with `this ledger has records from a newer backlot (<kinds>); upgrade backlot`; `backlot stage` pauses read-only for that studio while continuing sibling studios and projecting `needs_upgrade: true` + `unknown_kinds` in `plugin.backlot.summary`; and the Lot, Call Sheet, and studio frames display `"upgrade backlot"` (`docs/studio/ledger.md`).

## 0.4.16 — 2026-11-27

### Fixed

- **Persistent floats keep their configured size across restarts and config reloads.** Adopted floats look up `hc-tui.command` in `[[keys.command]]` on adoption, show, hide, and host resize (falling back to the stored or default size only when no binding matches), so an `80%` float stays `80%` instead of collapsing to half the pane.

## 0.4.15 — 2026-11-27

### Changed

- **Call Sheet zones, unified tonal surfaces, and single focus ring.** Added titled zone rules (`STUDIOS`, `WAITING ON YOU`, `HOLLYWOOD` with inline fold badge), persistent col-2 severity bars, fixed speaker columns with 2-line CJK wrap and relative age, `raised_field` compose styling with persistent empty placeholder, 1-row external drop shadow, shared two-tone footer hints, and unified `elevation.surface` / single-focus-ring styling across sidebar (`backlot` theme), Lot dock, Cast (`┄ closed (n) ┄` divider), and Call Sheet (`docs/studio/hollywood.md`, `docs/theme.md`, `docs/parity.md`).

## 0.4.14 — 2026-11-26

### Added

- **Make-before-break Hollywood agent switch (`backlot hollywood switch`, unified `HwSwitch` picker, `w` / `[switch w]` / `Switch agent…`).** Launches candidate Hollywood beside the live overseer with a redacted ledger brief and extracted conversation tail, commits config/routing only after readiness proof (keeping `hollywood-previous` readable for 10 minutes and rolling back cleanly on failure or cancel), pauses quota-blocked delivery, and blocks live `hollywood setup` without `--force-offline` (`docs/studio/hollywood.md`, `docs/keys.md`, `docs/studio/requests.md`, `docs/studio/guide.md`).

## 0.4.13 — 2026-11-26

### Changed

- **Layered modal popups with dimmed backdrops, breathing padding, rounded borders, and drop shadows.** Modals, wizards, navigator, peek, floats, Task Sheet, Reader, and menus now separate visually from the background using theme-derived surface elevation and shadows, fix wide CJK characters straddling popup and shadow edges, and add `[ui] popup_backdrop = "dim" | "none"` and `[ui] popup_shadow = true | false` toggles (`docs/theme.md`, `docs/keys.md`, `docs/parity.md`).

## 0.4.12 — 2026-11-26

### Changed

- **Studio switching moves to `Alt+PageUp`/`Alt+PageDown`, and `Alt+Left`/`Alt+Right` go back to the terminal.** Studios are a vertical list, so the studio step now lives on the page keys; the old arrow chords were word movement in shells and agent input boxes. `Alt+Up`/`Alt+Down` still move between a studio's people (`docs/keys.md`, `docs/studio/guide.md`, `docs/studio/panel.md`).
- **The Hollywood band shows one row per studio.** A READY row absorbs that studio's asks, other decisions fold into `+n`, and ASKS rows reply or acknowledge in place (`docs/studio/panel.md`, `docs/studio/ledger.md`, `docs/studio/limits.md`).

### Fixed

- **Stepping to a studio also switches the main pane.** `Alt+Left`/`Alt+Right` now shows the studio's last member (a role or a shell, else its producer, else its first live person or shell) instead of leaving the previous studio's pane up. Stepping from a terminal moves the keys to the landed member; stepping from the lot or the machines tree swaps the pane but leaves that surface in charge, so you can keep stepping or press `Enter`. A studio with nobody live leaves the pane as it is, quietly (`docs/keys.md`, `docs/studio/guide.md`).
- **Person questions no longer depend on recency.** `backlot tell user` stays a report, `backlot tell user --ask` is the explicit question, and `ask.acknowledged` lets the user mark one seen without answering it.
- **A rate-limit stall stays one attention.** Reset-aware episodes escalate in place, self-continuing runners wait out their own reset, and Claude's weekly-limit paid-choice dialog is never answered by the stage.

## 0.4.11 — 2026-11-26

### Added

- **Reopen a finished studio.** `backlot studio reopen --studio <s> --as user` records the reopening (`studio.reopened`), and recasting a role, `studio cast set`, adding tasks and answering permission prompts work again. Only you may reopen — a role or Hollywood is refused — and Hollywood may propose it as a `reopen-studio` card. The guide says when to reopen and when to start a new studio (`docs/studio/guide.md`, `docs/studio/hollywood.md`).
- **Hollywood can withdraw its own cards.** `backlot hollywood withdraw <card> --reason <text>` takes back an open card Hollywood proposed, recording who withdrew it and why (`card.withdrawn`); the client shows it as `withdrawn`. Only Hollywood's own cards, never yours or the stage's, and never one already applied, cancelled or stale (`docs/studio/hollywood.md`).
- **A newer card supersedes the older one it conflicts with.** When a new card targets the same single fact an open card already targets — a role's identity (`recast`), a person's terminal (`restart`), a studio's cast (`cast`), its finished state (`reopen-studio`), a studio name (`studio-new`), or Hollywood's identity (`setup`) — the older card is marked `superseded by c<n>` in the same append, so a batch apply can never run both (`docs/studio/hollywood.md`).
- **`backlot guide [<topic>] [--grep <word>]`.** Backlot's own documentation — every file in `docs/studio/` — is compiled into the binary and printed here: no topic lists them, a topic prints one, and `--grep` narrows either to the matching lines (over every topic when none is named). It needs no studio, ledger or core and never searches the disk. Every role prompt and Hollywood's now say their docs come from `backlot guide` and never from a disk search — the `find /`/glob-for-`guide.md` detours that only stopped at a permission prompt are gone — and the command is pre-allowed for every role on every runner that carries an allow list (`docs/studio/guide.md`, `docs/studio/design.md`, `docs/studio/runners.md`).
- **A read-only allow list for every role, on every runner.** `git status`, `git log`, `git show`, `git diff`, `git branch --list`, `git branch --show-current`, `ls`, `rg`, `wc` and `head` are pre-allowed for the producer, director, writer and actors alike, so a role's forensic reads never ask a person — previously only actors and the director got git reads, and only on `claude`, so a producer's `git log --stat` prompted. `claude` (argv), `cursor` and `cmd` (the role's `cli-config.json` / `.commandcode/settings.json`) and `cline` (its `PreToolUse.sh`) carry the set; `devin` now writes it into its per-work-area `permissions.allow` (unverified under `smart`); `codex` and `opencode` take no list. Only `git branch`'s two listing forms are rules — never the bare family, whose prefix would also reach `git branch -D`. The role prompts now name the set and say one plain command per shell call, since a `cd … && git log`, a pipe or `git -C` does not match (`docs/studio/runners.md`, `docs/studio/guide.md`, `docs/studio/limits.md`).

### Changed

- **The cast shows each role in full.** A role's state text and full model (with effort) wrap over up to four rows instead of being cut to the sidebar width; when the people do not all fit, the focused role keeps its height and the rest fall back to two rows.
- **The lot's person rows drop the runner and the model.** The cast already names them, so the row gives those cells to the name, task and state.
- **Roles read as one-cell badges.** `Ⓟ producer`, `Ⓓ director`, `Ⓦ writer` and `Ⓐ actor` (with its task) replace the role words in the cast, the lot, the Call Sheet and the Hollywood frames and band, each in its own theme colour; the state glyph is unchanged.
- **Group rules inside each studio block.** The producer, director, writer and actor groups are separated by a thin `├──┤` rule; an empty group draws none and the cursor steps over the rules.
- **An actor's prompt that waits on an unavailable director is routed to you.** When the director is rate-limited, stalled or gone, an actor's open `permission prompt` — one only the director could answer — is cleared `routed to the user` after a one-minute grace and re-raised `needs the user`, with the reason and the wait in its detail: *the director is rate-limited until 12:10; waiting 14m*. From then the prompt is the person's — the panel and Hollywood's `prompt` notice show it, and the director's `backlot approve` is refused — so a prompt no longer sits for hours behind a stalled director (`docs/studio/guide.md`, `docs/studio/design.md`).

### Fixed

- **A card is resolved and checked when it is proposed, not when it is applied.** A `--cast`, `--brief` or `cast` card `--file` is made absolute against Hollywood's working directory, and one that is not there is refused at propose. `propose studio-new` dry-runs the apply against the resolved files, so a card that could not apply is refused. The cast and brief are copied into the card's directory with their hashes; apply reads that snapshot, and a source file edited since makes the card `stale` (`the cast file changed after this card was proposed`). `card list` and `card show` print a one-line roles summary for a card that carries a cast (`docs/studio/hollywood.md`).
- **The studio name rule is visible.** `[a-z0-9_-]{1,16}` now appears in `studio new`'s usage and in `propose studio-new`'s help, and the refusal names it.
- **Symlinked working paths and cancelled remote attaches behave consistently across macOS and Linux.** Absolute snapshot inputs normalize through `normalize_resolve` just like relative ones, Cursor session lookup compares canonical `cwd` paths, and cancelling an in-flight `Attach::connect` open aborts immediately instead of waiting out `CLOSE_TIMEOUT`.

## 0.4.10 — 2026-11-26

### Fixed

- **The update hint survives a narrow sidebar.** When the full `↑v<latest>` doesn't fit the sidebar header — as happens as soon as the running version grows a digit, like `v0.4.10` — the hint now shrinks to a single `↑` (or `↻`) instead of disappearing, and that glyph is still the click that opens the update card. Only when even that doesn't fit does the hint go.
- **Person questions no longer depend on recency.** `backlot tell user` stays a report, `backlot tell user --ask` is the explicit question, and `ask.acknowledged` lets the user mark one seen without answering it.
- **A rate-limit stall stays one attention.** Reset-aware episodes escalate in place, self-continuing runners wait out their own reset, and Claude's weekly-limit paid-choice dialog is never answered by the stage.

### Changed

- **The Hollywood band shows one row per studio.** A READY row absorbs that studio's asks, other decisions fold into `+n`, and ASKS rows reply or acknowledge in place (`docs/studio/panel.md`, `docs/studio/ledger.md`, `docs/studio/limits.md`).

## 0.4.9 — 2026-11-26

A studio runs more than two actors at once: a new cast setting, `max_actors` (default 4), caps how many actors play together, the director is told a candidate is a kind of actor and to cast independent tasks in parallel, and `backlot status`, the panel and the Hollywood frames show `actors <live>/<cap>`.

### Added

- **A studio-wide actor cap, `max_actors` (default 4).** The cast caps how many actors play at once; only actors count — the producer, the director and the writer never fill an actor slot — and an actor being started counts too. A wanted actor past the cap waits `waiting for an actor slot` (distinct from a runner's `waiting for a <runner> slot`) and starts the tick one actor closes. It is part of the cast, so `backlot studio cast show|set`, `Edit cast…` and Hollywood `cast` cards change it; a value below 1 is refused. `backlot status` shows `actors <live>/<cap>`, and the panel and Hollywood frames show the same beside their cast.
- **The director casts in parallel.** The director prompt now says a candidate is a kind of actor (not a person), every cast starts a new actor with its own terminal, worktree and branch, one candidate can be cast to several tasks at once, and independent tasks should run in parallel — cast every task whose dependencies are met, up to the studio's actor cap, and let dependent tasks keep waiting. The producer's prompt asks for that split when it dispatches. Nothing in the code ever refused a second actor or capped it behaviourally; this makes the intent explicit (`docs/studio/guide.md`, `docs/studio/design.md`, `docs/studio/limits.md`, `docs/studio/ledger.md`).

## 0.4.8 — 2026-11-26

Change a studio's cast from the client: `Recast…` now works on actors, and `Edit cast…` on the studio menu opens the cast in your editor, shows what would change, and applies it on confirm. The same commands work over `--server`.

### Added

- **The cast changes from the client, and over `--server`.** The role menu's `Recast…` now sits on actor rows too, and the studio menu's `Edit cast…` opens the effective cast in `$EDITOR`, checks it with `studio cast set --dry-run`, shows the diff and records it on confirm. `studio cast show`, `studio cast set` (the file travels as content, never a path) and an actor `recast` all travel over the server queue when the client is on another machine. Also fixes a flaky `setsid -f` detach test by having its payload signal readiness (`docs/studio/guide.md`, `docs/keys.md`, `docs/studio/server.md`).

## 0.4.7 — 2026-11-26

A studio's cast is where it starts, not a lock: change its candidates, limits, checks, timings and role agents later with `backlot studio cast show|set`, recast an actor onto another agent, and let Hollywood propose `restart` and `cast` cards. The Hollywood band now reads as a conversation: a card or a silence shows under your line, the newest reply reads in full, and older turns fold into one row.

### Added

- **A studio's cast is a starting point, not a gate.** `backlot studio cast set --file <cast.toml>` changes a studio's roles, candidates, `[limits]`, checks and timings after it started — the cast file given to `studio new` now only initializes it; `backlot studio cast show [--json]` prints the effective cast as a cast file, and `--dry-run` shows the diff. Only what keeps the studio runnable is checked (a supported, installed runner, the effort and cline-model rules, a positive limit, caps that still seat the fixed roles). A fixed role whose identity moves is recast in the same apply. Live actors keep running, new limits apply to the next start, new checks run on the next delivery. `backlot recast` now also takes an actor key (`actor-<task>-c<n>`): the key, terminal and worktree stay, the conversation is new, and the task's deliveries and budget are untouched. Hollywood can propose these as cards: `recast` on an actor, the new `restart` and `cast` (`docs/studio/guide.md`, `docs/studio/hollywood.md`, `docs/studio/design.md`, `docs/studio/ledger.md`).

### Changed

- **The Hollywood band's talk shows a reply you can see, read in full, and the conversation that matters.** A card Hollywood proposes now draws as its own line under the person's line (`✦ proposed card c3 · acme-shop · pause t1`) and ends the live row like a report, so a recast that came back as cards reads as an answer where the person spoke; a card the stage proposed never joins the talk. An idle Hollywood whose newest `user ›` line still has nothing after it says `○ hollywood is idle and has not answered · open ↵` instead of going silent. The newest Hollywood line wraps to at most four rows at the band's width (two on a narrow/mobile band) with the Reader's CJK-aware wrap, so a long report's end — `choose 1`, `only you can publish: …` — is never cut; every other line stays one row. When the band is short the wrap gives its extra rows back before any waiting row is dropped. The talk keeps only the newest turn and the one before it, folding older lines into `… <n> earlier · ↵ read`, and the saved rows go to the waiting list (`docs/studio/hollywood.md`, `docs/studio/guide.md`, `docs/studio/design.md`).
- **The cast file no longer locks a studio, and an actor can be recast.** `backlot recast` accepts an actor key alongside the three fixed roles, and `backlot studio cast set` changes the cast after creation; what used to be refused as "not a fixed role" now names the task's current actor when the key is stale. The cast file given to `studio new` is the initial settings, not the only ones (`docs/studio/guide.md`).

## 0.4.6 — 2026-11-26

Use backlot from another machine: one server runs the studios and every other machine is a client. From a client you can start, finish, prune, delete and restore studios, browse the server's folders in the New Studio dialog, and approve cards, with every destructive step confirmed against the dry run you reviewed. Refused outward commands no longer count as waiting on you, a tell wakes a closed writer or director, an actor idling at its prompt keeps being pushed until it delivers, only you finish a studio, and Devin's SWE-2.1 models are in the cast picker.

### Added

- **Devin's SWE-2.1 models are in the cast picker** (`swe-2-1-max` … `swe-2-1-medium` and their Ultrafast
  variants). The default Devin model stays `swe-2-max`.
- **Use `backlot` from another machine (`--server`, `BACKLOT_SERVER`, `[client]`).** Both the TUI and CLI now accept `--server <host>[/<session>]` (default session `backlot`), `BACKLOT_SERVER`, or `[client] server` / `session` in `~/.config/backlot/config.toml` so you can view studios and run person actions against a hub server (`backlot-server`) with no local stage while leaving everyday local terminals unchanged. Off-hub person actions submit typed requests through `plugin.backlot.req` and wait for acks in `plugin.backlot.res` (reporting `server busy`, `request expired`, timeouts, or `not available through the server yet` for unsupported studio lifecycle verbs); CLI calls run on the hub itself still write the local ledger directly so they keep working across server restarts, and when the server terminal is stopped while `backlot-cat` is present, the TUI shows the command to start it without spawning anything itself (`docs/studio/guide.md`, `docs/studio/requests.md`, `docs/studio/panel.md`).
- **Adaptive Lot Reader with sibling stepping, raw OSC 52 copy, and inline `t` composer.** Reading any studio `✦` / `›` exchange row, Hollywood headline/report, actionable card, actor `records`, or Task & Delivery Sheet report/log opens an adaptive content-sized card centered in the modal surface with structured header metadata (additive optional `to`, `kind`, `task`, and `ts_ms` fields on `backlot/1` summaries), display-width-accurate CJK/URL/Markdown/log wrapping, and an undimmed beside Lot Dock whose `▌` cursor follows `←`/`→` (`[`/`]`) sibling stepping in place. Action strips adapt across width tiers (`[t] tell`, `[o] focus/reopen`, `[p] peek`, `[v] sheet`, `[y] copy`, card `[a] apply` / `[x] cancel`, `? keys`) while keeping `y` copy-only and `d` unbound so prompts are never answered by accident; pressing `t` or `i` opens an inline composer sharing drafts and `↑`/`↓` history (plus studio `Tab` `/verb` completion) directly with the Lot Dock or Call Sheet (`docs/keys.md`, `docs/studio/panel.md`, `docs/studio/hollywood.md`).
- **Single machine-wide server mode (`backlot server run|start|stop|adopt|service`).** Runs the existing daemon loop directly under `~/.local/state/backlot/server/` with an exclusive `server.lock` (`flock`) and renewed `server-lease.json`, blocking duplicate local `server run` instances and local `stage start|run` processes across sessions while routing local studio and Hollywood commands to `server/`. `server adopt [--dry-run] [--stop-stages] [--core <id>]` promotes an existing `<core_id>` state directory into `server/` with relative symlinks for live git worktrees, archives secondary/empty cores under `server/adopted-<stamp>/`, and leaves `server-pointer.json` tombstones (`managed by backlot-server (--session backlot)`); `server service [--print | --write]` generates the `Restart=always`, `RestartSec=2` user unit; and `studio new --remote` refuses with the Phase 2 placement message (`docs/studio/server.md`).
- **Policy-driven outward pushes, `CardAction::Outward` cards, and Call Sheet / Dock controls (Phase 1).** Feature-branch pushes to recorded studio remotes now pass under the default `recorded` push policy (`[push]` in cast/user config, with `any` and `none` modes, `protected_branches`, `allow_remotes`, `allow_tags`, and `allow_gh_pr`). Protected refs, tags, unrecorded remotes, and `gh pr create` are classified as cardable (`GuardVerdict::Card`), while force pushes, `--mirror`, unknown push transports, `core.*`/transport config overrides, and non-PR writes remain refused (`GuardVerdict::Refuse`), with shell/alias hardening across `guard`, `guard_shell`, `agy` `PreToolUse`, and `cline` POSIX `PreToolUse.sh`. Roles can also explicitly request carded outward execution via `backlot ask --run [--why <reason>] -- <command>`, validated for work-area containment, clean local git config, and pushed `HEAD` precondition on `gh pr create`. Stage proposes and executes applied `Outward` cards asynchronously (`outward/c<n>.log`, 120 s timeout with TERM→KILL escalation) in a clean person environment (`BACKLOT_*` and `GIT_CONFIG_*` stripped, guard shim dirs removed from `PATH`), re-verifying policy/git hygiene/staleness before spawning and delivering `"outward"` notices (`Succeeded`, `Failed`, `TimedOut`, `Denied`, `Stale`) back to the requesting role. Process-tree ancestor walking (`BACKLOT_TERMINAL`) guards `backlot card`, `--as user`, and the Phase-1 `perms revoke` stub against unguarded role invocations. `StudioSummary.outward_cards` surfaces open outward cards in both the Lot Call Sheet and Studio Dock with or without `[hollywood]` (deduped locally against `HollywoodSummary.cards`), supporting `a`/`y` (`card apply`), `x`/`d` (`card cancel`), `s`/Enter (`card show`), and remote hosts over `RemoteRunner`.
- **Start and end studios from another machine.** `studio new`, `finish`, `prune`, `delete`, `restore` and the New Studio dialog's `repos` / `runners` probes now travel over `plugin.backlot.req`/`plugin.backlot.res` like the other person verbs. The cast and the first message (`--cast [file|-]`, `--ask`, `--ask-file`) are read on the client and sent as content; the hub validates and canonicalizes `--repo` against its own filesystem and runs the same code as the local CLI, whose `--json` documents and ack results are now one struct. `studio delete` and `studio prune` (and `studio restore --name`) are reviewed: a dry run returns `{ report, confirm_token }` (`sha256` of the report's canonical JSON), the commit must echo it, and an unreviewed or stale commit refuses with `confirm this from a dry run first` or `the studio changed since you reviewed it; run it again`. Hub-local calls keep writing the ledger directly with no token, and `--remote` placement stays Phase 2. The server-connected TUI drives the same queue: its New Studio dialog probes the hub's version, folders and runners and sends the cast on stdin with the build brief as content, its delete/prune/restore dialogs keep the plan's `confirm_token` for the confirm, and a stale plan is shown in the dialog with `r` to review again — no client temp file, no local `stage start` (`docs/studio/guide.md`, `docs/studio/server.md`, `docs/studio/requests.md`, `docs/studio/panel.md`).

### Changed

- **Only you finish a studio.** `backlot studio finish` is the person's alone: a role that runs it — the producer included — is refused with `finishing the studio is the person's call; say in your report that it is ready, and they finish it from the lot`, and nothing joins the ledger. The producer reports that the studio is ready and what is still yours to do; the studio menu in the lot finishes it (`prompts/producer.md`, `docs/studio/guide.md`, `docs/studio/ledger.md`, `docs/studio/design.md`).
- **A refused outward command is informational, not the person's.** `backlot guard` now raises its `outward action` attention with `needs_user: false`, so a refusal the role's own turn moves past no longer counts toward the person's needs-you count, the lot pill or notifications — it stays on the studio's attention list and the role's row as `info`. The role's refusal line still tells it to `backlot ask` when it really needs the command, and the attention clears as `role moved on` as soon as the role writes anything else to the ledger after it (its next `progress`, a `tell`, or a later refusal), as well as once the stage delivers it new work. Reasons where only the person can act — a permission or trust prompt the stage will not answer, a user-addressed question, `cannot resume`, launch/prep failures, `over budget`, `agent error` and the escalated `owed` step — stay `needs_user: true`. Carded pushes and `gh pr create` are unchanged.
- **A tell wakes a closed writer or director.** A `backlot tell` to the writer or director while it is closed because it is not wanted now starts it again with the message delivered, the way a `plan` request does, unless the studio is finished: a delivered-pending tell keeps the role in the wanted set until the role answers it (its next ledger write, such as a step-boundary `progress`, or a `tell` back). A tell to an actor whose task is finished or abandoned is refused with a line saying so, instead of queuing mail nobody will read.
- **The selected studio stands out with an accent border, title chip, and bold strip/stacked label.** Whether or not the lot owns the keys, the selected studio (cursor studio, else `▸` current studio, else first studio) draws all frame edges (`╭ ─ ╮ │ ╰ ╯`) in `accent` with a bold high-contrast `accent` title chip (` ▸ <studio> `) in its top border, while unselected blocks stay muted in `surface1`; collapsed strip and stacked rows also highlight the selected studio's label in bold `accent`.
- **An actor that stops at its prompt keeps getting pushed until it delivers.** When the owed step is an actor's delivery on a running task, the nudge now names the task and says keep working until `backlot deliver`, do not end the turn with a progress line, and send a block to the reviewer with `backlot tell <reviewer> --file <file>`. If the actor answers only with a `backlot progress` line and goes idle again, a second, firmer nudge follows once the idle stretch passes `nudge_after_s` (every other step still gets one nudge ever). For that step only, a bare `role.progress` no longer counts as activity for the `owed` escalation or the `role active again` clear — any other ledger write, a commit or a work-area change still does. `backlot status` and the TUI role row show `idle <n>m` for a live role that has sat at its prompt longer than 60 s instead of plain `waiting` (`docs/studio/design.md`, `docs/studio/guide.md`, `docs/studio/panel.md`).

### Fixed

- **A cmd session created in the same clock tick as its role start is still found.** Session discovery now accepts a session file born up to 2 s before `started_ms` — the kernel's coarse file clock can stamp a file written just after the launch earlier than the start record — for `cmd`, and the same slack covers `agy`, `cline` and `codex` discovery; the `taken` set and the cwd check still decide which session is the role's.

### Security

- **Remote clients approve cards over the server queue; a role terminal stays a seatbelt away from your own controls.** Off-hub `backlot card apply|cancel` (CLI and TUI `a`/`x`) travel over `plugin.backlot.req`/`plugin.backlot.res` like the other person verbs. A role terminal cannot reach your queue, socket, server or a detached process: `hc run|exec|send|keys|connect` (reads stay allowed), interpreter code (`python -c`, `node -e`, a heredoc) that writes `plugin.backlot.req` or `doc.set` or reads the core socket, the detach tricks that leave the role's process tree (`systemd-run`, `tmux new -d`/`new-session -d`), and `backlot server run|start|stop|adopt|service` are refused by the PATH shims and by the `agy`/Cline command-line guards, with `hc run --bg 'backlot card apply c1'` refused outright. Ordinary commands keep working even when their words name the queue or the socket directory (`grep doc.set`, `cargo test -p herdr-core`). Roles run as your own Unix user, so this is a seatbelt against a confused or overeager agent, not isolation (`docs/studio/guide.md`, `docs/studio/requests.md`, `docs/studio/design.md`).

## 0.4.5 — 2026-11-25

The lot stays short: only the studio you are in shows everything, and closed seats and done tasks fold into one line each. `Alt+L` jumps to the lot, and backlot is now based on hc-tui v0.1.20.

### Added
- **`Alt+L` (`[keys] focus_lot`) focuses the lot on its last selectable row.** Pressing `Alt+L` opens/expands the right-hand lot dock (`lot · N`) if hidden or collapsed, focuses it, and scrolls the selection to its last selectable row (e.g. `› tell producer · / actions`) without entering Compose (`i`/`/` composes, `↑` walks up, `Esc` leaves). Pressing `Alt+L` while the lot is already focused jumps to the last row again without toggling the dock closed. Configurable via `[keys] focus_lot` (empty string unbinds), falls through to the focused program under `--plain`, yields to floats, modals, the Call Sheet, and running compose, and appears in the lot header, `?` help, launcher, and docs (`docs/keys.md`, `docs/studio/hollywood.md`, `docs/studio/panel.md`).
- **Core-document request queue, acks, and catalog (`plugin.backlot.req`, `plugin.backlot.res`, `backlot-cat`).** Added additive `EventBy.via` (`"doc"` for document-driven person actions), typed request/result/catalog schemas in `backlot-model`, shared typed person-verb handlers in `backlot-stage`, CAS client helper (`doc_client`), and stage consumer/publisher wiring with immediate `doc`-event wake plus startup/60s poll, 60s request expiry/future-skew checks, 24h persistent dedupe (`processed-reqs.jsonl`), strict size caps (32 queue / 64 acks / 64 KiB result), and hard refusals for `approve`/prompt/outward/non-person inputs and interactive prompt clearing (`docs/studio/requests.md`).

### Changed

- **Synced with hc-tui v0.1.20:** a shown float takes every key except its popup chords and `PageUp`/`PageDown` page its own scrollback, focus moves to a sibling pane when a pane's program exits, unnamed workspaces follow the focused terminal's live folder (and new workspaces work on an empty core), closed `herdr-app` spaces and tabs stay hidden, child terminals ended with `die_with_parent` auto-reap, `[ui] agent_panel_space_headers` adds optional space headers, and official `hc` compatibility aligns with 0.1.22 (`7cb4de47`).
- **The lot folds unselected studios and rolls up closed seats and done tasks.** In lots with two or more studios, only the selected studio (where the dock cursor sits, else the `▸` current studio, else the first studio) renders its full block; every other studio folds to its frame and live roles, falling back to stacked one-line rows when cramped, and moving into or clicking a folded studio unfolds it cleanly without jumping the cursor. Inside a full block, closed seats fold into one dim `□ <n> closed · <names>` line (first-seen order with `×k` counts, toggled per studio by `Space`/`Enter`), and accepted tasks fold from 2 tasks on as `✓ <n> done · <ids>` (toggled by `Space`/`Enter`).

### Fixed

- **Plain `backlot` folders and git checkouts stay visible and reachable with `Ctrl+K` / `Ctrl+J`.** `is_backlot_stage_space` now matches only the internal `herdr.space = "backlot"` space (`space:7:backlot`) instead of every workspace whose label is `"backlot"`. Previously, any plain shell in a `backlot` directory or git checkout disappeared from the left `machines` tree and from `previous_workspace` / `next_workspace` cycling in studio mode.

## 0.4.4 — 2026-11-25

"Needs you" now means it: a studio row stops asking for you once the role it was about has moved on.

### Fixed

- **Stale "needs you" rows clear by themselves.** An `owed` escalation clears (`role active again`) once its role writes to the ledger again, for example while the person talks it through, and raises again only after the role sits idle a whole `escalate_after_s` with the step still owed, counted from its last ledger write. An `outward action` refusal clears (`role moved on`) once the stage delivers the role new work. Before, both stayed "needs you" until the step was done or someone cleared them by hand.

## 0.4.3 — 2026-11-25

Hollywood can change its own agent with one card. When you ask it to switch to another runner or model, it proposes a `setup` card showing the old and new identity; applying it rewrites `[hollywood]` (keeping `start`) and restarts Hollywood once, and the new Hollywood greets you with what changed instead of re-researching. The Call Sheet title row's `m` menu also offers "Change Hollywood's agent…" directly.

### Added

- **Hollywood self-setup card and Call Sheet title menu.** Added `CardAction::Setup` (`backlot hollywood propose setup --runner … --model … [--effort …] --why …`), validated at birth like `hollywood setup` against a `HollywoodIdentity` base and displaying `Hollywood: <old> → <new>`. Applied cards write `[hollywood]` while keeping `start` and all other keys, record `card.done` before requesting one fresh restart, and start the new Hollywood with a takeover first prompt (`re-cast from <old> → <new>`), plus a `card.done` passive outcome note (`Hollywood re-cast to <new>`). Added the Call Sheet title row `m` menu (`Change Hollywood's agent…`) opening the prefilled `Recast…` runner/model/effort picker directly via `hollywood setup`. Updated `prompts/hollywood.md`, `prompts/hollywood-cli.md`, `docs/studio/hollywood.md`, and `docs/keys.md`.

### Fixed

- **`hollywood setup` preserves `[hollywood].start` and detects model/effort changes.** Rewriting `[hollywood]` now keeps `start` and all other keys (instead of reconstructing the table from scratch) and lists `agy` among supported runners; `hplan` now triggers a fresh restart when Hollywood's model or effort changes on the same runner.

## 0.4.2 — 2026-11-25

This release reworks how the person and Hollywood talk. The person's messages now reach Hollywood first and inline,
ahead of stage notices, which are fewer: no notice for an applied card, and clean outcomes ride along as context instead
of waking Hollywood. Alt+Y opens the Call Sheet ready to type, and every `›` line keeps an input history on Up and Down.
A cast role that has not started yet, such as a recast writer waiting for a plan, now shows as standby.

### Changed

- **Hollywood two-lane inbox & notice hygiene.** Hollywood inbox now delivers user messages first
  and inline (merged in order with a deferred-notice footer), filters closed/`info`/duplicate card
  notices, supports `--answers` (`message.seen`) to prevent re-delivering answered messages, and
  refreshes `AGENTS.md` on adopt.
- **Call Sheet `Alt+Y` Compose landing, universal `›` history, `Esc` resting, and 3-zone `Tab` ring.** Call Sheet `Alt+Y` now opens straight into Compose from Hidden or Collapsed, adds shell-like `↑`/`↓` message history to every `›` line (Call Sheet and Studio Dock), uses `Esc` to leave Compose, and cycles `Tab` across Compose → Waiting → Studios.

### Fixed

- **Show unstarted fixed roles as `standby`.** Fixed seats cast by a studio (`producer`, `director`, and `writer` before the director asks for a plan) are now listed in their usual summary slot with `state: "standby"` and their effective recast or cast identity instead of being absent before their first start. Both the cast tree and the dock render `standby` rows dim with no activity glyph or counts and a hint line (`starts when the director plans` for `writer`, `starts with the studio` for `producer` and `director`), explain why `p` and `Enter` are unavailable, keep `Recast…` active in the `m` menu and `Ctrl+B ?` launcher, and report `writer starts when the director asks for a plan` on `backlot recast` and Hollywood recast card outcomes when the role has not started yet.

## 0.4.1 — 2026-11-25

This release swaps the studio and role keys, so `Alt+Left`/`Alt+Right` step between studios and `Alt+Up`/`Alt+Down`
between a studio's cast, and stops counting a role's question as waiting on the person once the person has answered it
in the role's own terminal.

### Changed

- **Swapped `Alt+arrow` studio navigation defaults.** `Alt+Left`/`Alt+Right` now step studios (`previous_studio = "alt+left"`, `next_studio = "alt+right"`) and `Alt+Up`/`Alt+Down` step cast members inside a studio workspace (`previous_role = "alt+up"`, `next_role = "alt+down"`); to restore the old layout, set `previous_studio = "alt+up"`, `next_studio = "alt+down"`, `previous_role = "alt+left"`, and `next_role = "alt+right"` under `[keys]` in `~/.config/backlot/config.toml`.

### Fixed

- **An ask answered in the role's terminal stops waiting.** When a role asked the person with `backlot tell user` and the person answered by typing into the role's terminal, the panel kept `ASKS`, `? asks you` and the needs-you counts. The stage now records `ask.answered` when the role starts a turn the stage did not cause (a prompt hook signal, or `waiting` → `working` for runners without one); the question stays in the exchange. A person's recast no longer clears an ask.

## 0.4.0 — 2026-11-24

This release lets agents that never report progress serve as studio roles. The stage now raises a stall only when a role
shows no sign of life at all: no hook signal, no screen change, no busy child process, no work area change and no
ledger event. A dialog on a role's own screen is escalated, never answered by the stage, and an outward action such as a
push, `gh`, a deploy or an install is refused and escalated to the person. agy, cmd and Devin get hook signals. A role
may report one line with `backlot progress`, and the panel shows it next to the command the role is running. Around
that, studios gain lifecycle actions (restart or recast a role, free work areas, delete with an archive and restore),
notifications wherever the person is looking, one needs-you list, each studio's next step, and a keyboard-driven left
tree.

### Added

- **One-line role progress & live descendant command display (D5 / R7e).** Added
  `backlot progress "<line>"` (`--file`, `--text`, `--stdin`) recording `role.progress`
  (control chars stripped, collapsed to one line, capped at 200 chars) in `backlot-model`
  (`progress.rs`, `RoleProgress`, `RoleRunning`, `EventKind::RoleProgress`, `HollywoodKind::RoleProgress`)
  and `backlot-stage` (`args_studio.rs`, `commands.rs`, `cli.rs`, allowed across all role prompts
  and runner base rules; returns `Fail::Usage` naming `BACKLOT_ROLE`/`BACKLOT_STUDIO` outside a role env,
  with no stall/nudge obligations). Extended D4 process-tree probing (`liveness_diff.rs`, `liveness.rs`,
  `live.rs`, `daemon.rs`) to track `deepest_descendant` `argv` (capped at 60 chars) under
  `RoleSummary.running` / `LiveRole.running` / `RoleState.running` only while `work == working`;
  `RoleSummary.doing` and `LiveRole.doing` stay unchanged (`Option<String>`) for older clients.
  Updated `backlot status`, `backlot status --json` (per-role `progress` and `running`, once each),
  `hc-tui` panel (`panel/working_line.rs`, `PersonLine::Working`, client wall-clock ages via
  `update_state::now_ms()`), and studio docs to show `working <dur> · "<progress>" <age> ago · <running> <dur>`
  with progressive narrow-width fitting.

- **Unified six-source liveness evidence replacing separate stall clocks (D4 / R7d1).** Added
  `backlot-stage/src/liveness.rs`, `liveness_probe.rs`, `liveness_diff.rs`, `liveness_work.rs`, and
  `runners/normalise.rs` (+ `normalise_strip.rs`), plus `RoleLastEvent` / `last_by_role` in
  `backlot-model`: one `Evidence` track per `(studio, role)` follows hook signals, mid-turn
  `activity.revision` (`revision_stalls`), per-runner normalised screens (stripping spinners,
  timers, `Thought for …` headers, token counters, and status clocks while keeping the send gate on
  raw screens), local process trees (`term.pid` via `/proc` on Linux or `ps` CPU-only on macOS,
  10 s sample throttle, root CPU/I/O floors of `8 jiffies/s` and `16 KB/s` measured on `agy` and
  applied only without session hook signals, and exited `cutime+cstime`), local git work areas
  (`HEAD`, resolved ref, `.git/index` mtime, and 60 s `git status --porcelain` hash), and role
  ledger events (`by.role`). Kernel inode lock waits (`lock_inode_wait`) get a `3 × stall_limit_s`
  threshold (`waiting on: <argv> for <dur>`); pure screen animations stall with
  `screen animates only (spinner)`; any moving evidence clears `stalled` naming its source. Added
  `spin:` to `tools/fake-runner.sh` for spinner harness tests.

- **Signal & guard hooks for `agy`, `cmd`, and `devin` (R7d2).** Added `--runner <name>` to
  `backlot hook` normalizing `agy` (`conversationId`, `hookEventName`, `PreInvocation`/`PostInvocation`)
  into `signals.jsonl` and enforcing `guard_rules` on `agy` `PreToolUse` (`run_command`
  `CommandLine`) with `role.refused`, deduplicated `outward action` attention, and a 1.5 s fail-open
  budget returning `{"decision":"allow"}` / `{"decision":"deny","reason":...}`. Wired per-work-area
  byte-preserving hook files on every start and resume for `agy` (`.agents/hooks.json`), `cmd`
  (`.commandcode/settings.json`), and `devin` (`.devin/config.local.json`), excluding new files in
  `<git>/info/exclude` (following linked-worktree `commondir`) and leaving tracked files untouched with
  a `hooks unavailable` Info attention and launch log. Updated `caps.rs` (`agy`, `cmd`, `devin`
  `hooks`, and `devin` `prompt_detection.hook = true`) and regenerated `docs/studio/runners.md`.

- **Dialog escalation, `agy` work states, and turn-level revision stalls (R7b).** Disabled
  structured `activity.revision` stall tracking for runners whose revision only bumps on turn
  completion (`mid_turn_revision: false` for `agy`); wired `agy` 1.5.16 work states, prompt
  blocks, and `Native` status caps from R7a; added D2's 12-line generic dialog fallback rule in
  `runners/dialog.rs`; raised, routed (`actor` → reviewer, `director`/`writer` → `producer`,
  `producer`/Hollywood → `needs_user`), and cleared (`dialog closed`) `question` attentions for
  non-permission dialogs while keeping `gate_open` closed; and denied Claude `AskUserQuestion`
  while instructing role prompts to use `backlot ask` / `backlot tell`.

- **Outward-action guard (`backlot guard`, shims, git hooks, and `agy` deny rules).** Every launched role (including Hollywood) gets `<role>/bin` first on `PATH` (ahead of `exe_dir`) with `gh`, `hc`, `scp`, `rsync`, `ssh`, `npm` and `cargo` shims, plus `GIT_CONFIG_*` `core.hooksPath` pointing at `<role>/git-hooks` (appended without clobbering existing `GIT_CONFIG_*`, refusing `git push` via `pre-push` while passing client git hooks through to the repository's own hooks). Refused commands exit 126, record `role.refused` in studio ledgers and raise one `outward action` attention (`needs_user: true`) per episode. `agy` launches also splice the 14 `command(<prefix>)` entries (without trailing ` *`) into `.agy-settings.json` `permissions.deny`.

- **The lifecycle actions in `Ctrl+B ?`.** A `lifecycle` group lists `Restart <role> ·
  <studio>`, `Recast <role> · <studio>`, `Free work areas · <studio>` and `Archived studios ·
  <machine>`, filterable by role, studio or machine name.

- **Archived studios in the left tree.** When a machine's `studio list --archived --json` is
  non-empty the finished group gains an `Archived (n) …` row; Enter lists each entry (name,
  stamp, repo, requirement) and `Restore as <name>` runs `studio restore` with `--dry-run`
  first, then for real. The archived list is cached per machine like the ledger list.

- **`Free work areas (prune)…` and a finish guard.** A finished studio's menu fetches
  `studio prune --dry-run`, shows its plan, and then prunes for real. `Finish studio…` on a
  studio with no requirement and no tasks asks `Nothing was built yet (no requirement, no
  tasks). Finish anyway?` and passes `--force`.

- **Restart and recast from the role menu.** A live or stuck role's menu offers `Restart <name>`
  — a two-choice confirm, `Resume its session` (the default when its runner keeps a resumable
  session) or `Fresh start`, running `backlot restart --as user` on the studio's machine.
  Hollywood's own menu carries `Restart Hollywood`. The fixed seats — producer, director, writer
  — add `Recast…` (runner, then model, then effort from `backlot runners --json` and each
  runner's caps; a no-effort runner has no effort step, an optional one allows empty) and no
  longer offer the `Close` that the command refuses on them.

- **Studio events notify the person, wherever they are looking.** The client now derives
  notifications from the `backlot` documents, not only from pane status words: a role's
  unanswered question (`producer asks: <question>`), a user-owned prompt on a role or on
  Hollywood (`hollywood needs you: <command>`), a Hollywood reply
  (`hollywood replied: <headline>`), an open card (`card waiting: <action>`), a studio every
  task is done on (`acme-shop is ready to finish`) and a stage that stopped with live studios
  (`stage stopped on host-a`). Each event rides the existing settle → queue → TTL pipeline with
  the same `[ui.sound]` and `[ui.toast]` config, fires once per ledger seq (the first document
  after start seeds silently, and a reconnect reseeds), and is suppressed when its target is
  already focused, exactly as a watched pane is. The toast's key (`prefix+o`) or a click opens
  the row's target — the role's terminal, `bl-hollywood`, the Call Sheet on that card, the
  studio, or the dock's `stage stopped` row (selected, never started: `s` stays the person's
  press). A new `[ui.toast] studio = false` (default `true`, backlot-only) turns them off;
  `--plain` emits nothing.

- **The lot shows who runs on what.** Every person row in the studio dock now carries a
  dim runner tag before its state word (`claude`, `cmd`, `agy`, `codex`, `devin`,
  `cursor`, `cline`, `opencode`, `fake`) and, while the frame has room, the cast's short
  model form. The state word keeps the right edge and the name and task keep their cells:
  the badge uses only spare space, dropping the model first, then the tag, so the name
  truncates only when it alone overflows.

- **"Restart to update".** When the local stage's published `backlot_version` (with its
  published `backlot_build`, compared once the versions are equal) or an installed
  `backlot --version` from the six-hour machine probe is newer than the running client,
  one dim line closes the lot: `backlot <new> installed — restart the client to update
  (q, then backlot)`. Strict semver decides; an older stage never draws it. The build id is
  compiled in from git (`HEAD`, `-dirty` while the tree has changes), and
  `backlot --version` prints it as `backlot 0.3.0 (abc123def456)` so equal-version rebuilds
  are still distinguishable.

- **The left tree answers to the keyboard: the launcher's machine rows.** `Ctrl+B ?`'s
  `machines` group now carries, per machine, `Stage log · <machine>`,
  `Unfold finished studios (n) · <machine>` (or `Fold …`) and `Machine menu · <machine>` — the
  latter opens the same menu a right-click does — beside the existing stage rows, all filterable
  by machine name.

- **The left tree answers to the keyboard: focus, movement and row actions.** `Ctrl+B t` moves
  the keyboard into the left machines tree (opening the sidebar if it is collapsed) and
  highlights the row for the current place; `↑`/`↓` (and `k`/`j`) move the highlight and the
  section scrolls to it; `Enter` runs the same action a left-click does — a workspace row focuses
  its terminal, a stage-down studio starts the machine's stage, the `finished (n)` fold toggles,
  a finished studio opens its menu, a machine row folds its section — and `m` opens the row's
  context menu. `Esc` returns the keys to the terminal. `Ctrl+B t` is free in the default keymap
  (`Ctrl+B Tab`/`Ctrl+B h` would collide with the pane cycle/focus bindings).

- **The empty states say what to do.** With every stage down and no published studio, the lot
  now says `<n> studios on stopped stages — s to start` (starting that one stage when a single
  machine holds them all) instead of `no studios`, and the cast says `stage stopped — s to start`
  instead of drawing blank.

- **No truncated ids in the tree's stage-down row.** The tree's stage-down row puts the studio
  name first and shortens its tag to `down`, so a 10–12 character id fits whole at the default
  sidebar width instead of reading `beta-too…`.

- **A new studio starts with what to build.** `backlot studio new --ask <text>` (or
  `--ask-file <f>`) queues the person's first message to the new producer as the same
  `message.queued` a `backlot tell producer --as user` records, so the stage delivers it to the
  producer's terminal as its first `[backlot] user → producer: read <file>` line. An empty ask is
  refused and records nothing; `--dry-run` restates its first line. The New Studio dialog's step 2
  gains an optional **What should this studio build?** field — multi-line, `alt+⏎` adds a line,
  `Ctrl+E` edits it in `$EDITOR`, empty is today's behaviour — whose first line shows on step 4's
  summary card under `First ask`; a non-empty brief rides the create as `--ask-file`, written to a
  temp file on the target machine. The producer's prompt now reads a first `tell` from the user as
  the requirement brief and records it before asking "What would you like us to build?".

- **Every machine's studios in the left machines tree.** A machine whose stage is down — or that
  published no document — now lists its studios from `backlot studio list --json` (run locally or
  over `RemoteRunner`, cached and refreshed on a stage change or every 30 s at most), dimmed with
  a `stage down` tag; Enter or a click on one starts that machine's stage. Each machine also
  carries a folded `finished (n)` row under its live studios that unfolds with Enter/Space (or
  the machine menu's `Unfold finished studios (n)`), and a finished row opens the existing
  finished-studio menu. A machine that cannot be reached shows one `unreachable` line instead of
  an empty tree, and the tree scrolls to the machine row of the studio the selection lands on,
  so a row never drops out of a short sidebar. The cast explains itself: with no studio current
  it shows the only live studio's cast, or one dim `select a studio (Enter on it)` line. Starting
  the stage keeps the focus where it was (from the opening page it lands on a studio or the lot,
  never the stage tab); the stage's terminal is read-only to keystrokes, its bar reading
  `stage log — read only`, and the machine menu's `Stage log` opens it as the observe-only peek.

- **Restart a stuck role in place.** `backlot restart --person <role> [--fresh] [--reason <r>]`
  reloads a live or lost producer, director, writer or actor under the same identity: the stage
  stops its terminal deliberately (`role.closed`, reason `restarted` — never a loss) and launches it
  again, resuming the recorded session when the runner supports it, or starting a new one with
  `--fresh`. The role's ledger row carries `restarted`, which the summary and Hollywood read. The
  same request reloads Hollywood itself (`restart --person hollywood`, its own `role.restart`).

- **Archive list and restore.** `backlot studio list --archived` lists the studios `studio delete`
  retired — name, stamp, repo and last requirement title — and `backlot studio restore
  <archived-name> [--name <new-name>] [--dry-run]` copies one back under `studios/` as a finished
  studio, refusing a name already taken. `docs/studio/guide.md` gains a finish/prune/delete/restore
  table.

- **Hollywood's terminal starts at a readable size.** `bl-hollywood`'s `terminal.run` now carries
  an initial grid of at least 100 columns and hc's `200×120` default, so a person who peeks or
  focuses it sees its answers instead of a 21-column strip. Peeking stays
  strictly read-only: a peek attaches as an observer, which never sends a size, so no client view
  can narrow it — only focusing it into a pane does (H3).

- **Hollywood's AGENTS.md carries a generated CLI reference.** The stage writes one line per
  command Hollywood may run, with its flags, sliced from the CLI's own usage strings
  (`args_usage.rs`, `args_hwood.rs`) at every start, and substitutes it for `{{CLI_REFERENCE}}`
  in the prompt. A drift test regenerates the checked-in copy (`prompts/hollywood-cli.md`) and
  fails when a usage string changes without it. The prompt says to use the reference and run
  `--help` only for a command it does not list, so Hollywood never probes its own CLI or blocks
  on a prompt for it (H2, P5).

- **Hollywood is fed facts, not snapshots.** Every attention Hollywood can read — in
  `backlot status`, in a notice body, in the status commands it runs — now carries its class
  (`needs you` / `stuck` / `info`), its age (`raised 2h ago`) and, for a screen snapshot, when the
  screen was taken (`screen at 14:02, may be stale`). Each role line also carries its current live
  work state (`working`, `waiting`, `blocked`), read from `<state dir>/live.json`. The stage writes
  that file on a change and a heartbeat (at most every 5 s), and a reader drops a file older than
  15 s — after the stage stops, `backlot status` says `stage not running — live state unknown`
  instead of the last `· working`. Before this, Hollywood read a launch-time sign-in snapshot
  as the producer's current state and reported a healthy producer as "not signed in". Its prompt
  now says: decide from the role's current state, never from an old snapshot, and never report
  `info` bookkeeping as a problem. `AttentionClass::label` is the one wording every surface reads.

- **Hollywood's bar shows what it is doing, and asks you when it needs permission.**
  The summary's `hollywood` object now carries `doing` (the terminal's reported
  status, read and capped like a role's), and — while a permission prompt stands on
  `bl-hollywood`'s screen — `attention`, `attention_user` and `attention_detail`
  (the command the picker asks about). The expanded Call Sheet draws one live row
  under the newest `user ›` line while that line has no reply after it: `… sending
  to hollywood` while the message is still in the outbox, `⠶ hollywood: <doing>` (or
  `⠶ hollywood is working`) while it works, and `⚠ hollywood asks: <prompt>` at a
  prompt. The prompt row takes `y` allow once, `d` deny, `p` peek and Enter to focus
  `bl-hollywood`; `y`/`d` run `backlot approve --person hollywood --decision …`,
  which records `role.approval` in Hollywood's own ledger. The stage sends the
  runner's one-time key (`enter` on cmd's `❯ 1. Yes`), never "don't ask again", and
  only while the prompt the decision answered still shows. Hollywood's cmd launch
  also pre-allows the read-only `backlot --help` and `backlot help`, so it can read
  its own CLI without a prompt.
- **One attention class per reason.** `backlot_model::attention::AttentionClass::of` sorts every
  reason the stage can raise into `needs you`, `stuck` or `info`: a person's prompts, refusals,
  failed launches and budget overruns are theirs; a stall with nudges left, a rate limit or a
  connection error is `stuck` until the stage escalates it; `session id not found`,
  `inherited XDG_CONFIG_HOME` and `cursor dir was open` are stage bookkeeping. An unrecognised
  reason is `needs you`, so nothing important is hidden. The role summary carries the class as
  `attention_class`, and `docs/studio/panel.md` holds the full table.
- **One honest state per person, in plain words.** A person row now shows exactly one state, in
  this priority: `needs you · <what>`, `asks you · <question>`, `stuck · <reason>`,
  `working · <doing>`, `waiting`, `ready`. `info` attentions — the stage's own bookkeeping such as
  `session id not found` — never change the state; they show only in the role's drawer and the
  sheet's overview, dimmed. The old `stalled` label is gone: a `stuck` episode reads `stuck …`,
  peach, and a needs-you attention that is not a prompt reads `needs you · …`, red. A live
  producer with `work: waiting`, `doing: idle` and an open `session id not found` now reads
  `ready`, not `! stalled`.
- **The producer's questions reach the person.** The producer's prompt now says every question to
  the user — including the first "What would you like us to build?" when no requirement is
  recorded — also goes through `backlot tell user --text <question>`, while the terminal stays the
  conversation. The role summary carries the newest unanswered `tell user` as `asks`, which the
  person row shows as `asks you · <question>`; a user `tell` back to that role — or any later
  ledger action the role records itself, such as a revised requirement, report or delivery —
  answers it, while stage-written events do not.
  `backlot tell user` is covered by every runner's pre-allow list.
- **One needs-you list everywhere.** One function builds it from every machine's `backlot`
  document — user prompts, roles with a needs-you attention or an unanswered question, Hollywood
  with a user-owned prompt (`HOLLYWOOD asks: …`, taking the same `y` allow once / `d` deny /
  `p` peek / Enter as its live row) or a blocked screen without one, studios with no requirement,
  stopped stages, open cards and ready studios. The Call
  Sheet's rows, the lot pill's urgent count and the band's calm row read it, so
  `✓ nothing waiting on you` shows only when the list is empty; the misleading `!N flagged`
  suffix is gone, and a `stuck` role shows on its own row.
- **Every studio shows its next step.** The dock's studio row and the Hollywood frame carry one
  `next:` line from the studio's own state: `tell the producer what to build` when no requirement
  is recorded (Enter on the studio row or `t` opens the producer tell input), `director reviewing`
  while tasks are in review, and `finish (f)` once every task is accepted. Any other state draws
  nothing.
- **Recasting a fixed role.** `backlot recast --person producer|director|writer
  --runner <r> --model <m> [--effort <e>] [--permission-profile
  standard|worktree] [--reason <r>]` records `role.recast` in the studio's
  ledger. The reduced state uses the new identity for that role from then on;
  every earlier event keeps the identity it recorded, so deliveries and reviews
  stay attributed to whoever made them. The stage closes the old terminal with
  `role.closed` (reason `recast` — never a loss) and starts a fresh conversation
  under the same `bl-<studio>-<role>` name, never resuming the old runner's
  session; queued messages stay queued for the new terminal, and its first
  prompt says it takes the role over and must read `backlot status` and
  `backlot records` first. The command reuses `studio new --dry-run`'s runner,
  effort and cline-model rules and the studio's `[limits]` seat check, and is
  the user's alone. Hollywood gains a `recast` card (`backlot hollywood propose
  recast …`): its base is the role's current identity, its text reads `recast
  director → cmd/deepseek-v4.1-flash`, and its execution records `role.recast`
  `by: user` with the `c<n>` marker so a restart repeats nothing.

### Fixed

- **Archived-studios footer overlap, Opening Page prefix chords, and narrow stopped-stage hints.**
  The archived-studios restore list now places its `↑↓ move  ⏎ restore as…` hint on its own row
  above the `[ ↵ choose ]` / `[ esc cancel ]` buttons so they no longer overlap; the Opening Page
  now lets direct bindings and `Ctrl+B` prefix chords (`Ctrl+B t`, `Ctrl+B ?`, etc.) through while
  still consuming unhandled bare keys; and the stopped-stage rows in the 26-column cast and
  38-column lot dock switch to compact `· s start` phrasing when narrower so `start` is never
  truncated.
- **A prompt row promises only the keys that work.** A user prompt on a runner with no approval
  key (`opencode`, `cline`, `agy`) used to show the same `y`/`d` cue as cmd or claude, so the
  person answered and nothing went out. Those rows now read
  `answer in its terminal (Enter)` instead — their `y`/`d` record no decision, the Call Sheet's
  chips, footer and the role menu offer no Allow/Deny, and `p` (peek) and Enter (focus) stay. The
  needs-you list entry is kept. Driven by `can_answer_prompt` from the previous commit.
- **A permission prompt is found and named whatever the terminal's width.** A
  `bl-hollywood` resized to 21 columns, with cmd's picker on screen and its
  structured status `kind: permission` / `state: blocked`, published `work:
  blocked` but no prompt row: `hollywood_prompt` still gated on the
  width-sensitive screen classifier, and its detail took only the line under the
  sentence — a middle fragment of a wrapped command. The prompt now stands
  whenever the combined signal says blocked (structured status, hook signal or
  screen), the detail is unwrapped from the title or `needs to` sentence down to
  `Press [ctrl+e]` or the picker (cmd's whole command, the other runners'
  question), and a prompt no channel names publishes `permission prompt`. Picker
  detection joins the screen's lines first — cmd's wrapped `❯ 1. Yes` /
  `2. Yes, don't ask` / `3. No` is enough — for roles and Hollywood alike; cmd's
  and cline's prompt blocks also open at their sentence/banner when a narrow
  screen has scrolled the `─` rule away.
- **An agy role's session is found again on agy 1.5.14.** The conversation db no longer always
  embeds the workspace's `file://` URI, so the byte scan found nothing and the role raised
  `session not found` after 60 s. The stage now reads agy's own
  `~/.gemini/antigravity-cli/cache/last_conversations.json` first — a cwd → last-conversation map —
  and takes the id it names for the role's cwd when that `.db` exists, is new enough and unclaimed.
  A missing, unreadable or malformed map falls back to the old byte scan, so older agy is unchanged.
- **A restarted stage looks for a role's session again, so installing the fix repairs a stalled
  role.** The ten-minute discovery stop is measured from the later of the role's start and the stage
  process's own start. A `role.started` replays unchanged across a restart, so a role already past
  the stop previously kept its open `session not found` forever; now a restarted stage re-scans it,
  records `role.session` and clears the attention on its own.
- **A cmd role's extra directory really stops the outside-workspace prompt.**
  `--add-dir` only feeds the model's `<workspace>` context; the tool permission check
  builds its runtime without that list and reads
  `permissions.additionalDirectories` from the project settings file instead. The
  stage now writes the same directory there — the studio state directory for a role,
  `<base>/studios` for Hollywood — beside `allow` and `deny`, splicing into an
  existing file and keeping every other key. So a stage-sent message read no longer
  stops at `Outside the workspace — …`. The `--add-dir` flag stays: it still gives
  the model the directory as context.
- **Hollywood never resumes with another runner's session, and records its own
  cmd session.** A `role.state closed`, or a `started` that carries no session, now
  clears the recorded session id — after a runner change to `cmd`, the old Devin id
  no longer survived to `cmd -r <devin id>`, which answers `No session named …`. A
  resume also refuses any id whose recorded runner differs from the one being
  launched. Hollywood's post-launch discovery already ran for studio roles; with the
  stale id gone it now records `cmd`'s session from
  `~/.commandcode/projects/<slug(hollywood cwd)>/` on a `role.state started`, so a
  lost Hollywood resumes its own conversation, and falls back to the existing rule
  when discovery finds nothing.
- **cmd roles and Hollywood read their state files without a prompt.** A `cmd`
  launch now passes `--add-dir`: the studio's state directory for a studio role,
  and `<base>/studios` for Hollywood, the sibling of its `<base>/hollywood` cwd.
  A role's cwd is its worktree and Hollywood's is `hollywood/`, so the message
  files the stage sends (`<studio dir>/messages/<n>-….md`) lay outside cmd's
  workspace and every read stopped at `Outside the workspace — …` — while the
  prompt is open the stage's guarded send never delivers. The flag is per run and
  rides fresh and resumed launches alike.
- **A user config's `[runner_env]` now reaches every role's launch.** `hollywood
  setup` writes the runner's `PATH` into `~/.config/backlot/config.toml`, but the
  stage read `[runner_env]` only from the per-core `config.toml`, so the next
  Hollywood launch failed with `cannot start "cmd": No such file or directory`.
  The stage now reads the user config's `[runner_env.<runner>]` as a lower layer
  than the per-core one — `agent.env` and `[env_file]` first, then the user
  config, then the per-core table, which wins on any key it sets. Only
  `[runner_env]` is read from the user config; its `[env_file]` is ignored, and a
  malformed user file refuses with the position only, like the per-core one.

### Changed

- **Finishing an empty studio needs `--force`.** `studio finish` on a studio with no requirement and
  no tasks refuses (`nothing was built yet (no requirement, no tasks) — add --force to finish
  anyway`).
- **Finishing clears stale questions.** A finished studio shows no open `tell user`: the finish is
  the answering event, so the producer's old `What would you like us to build?` no longer lingers.
- **`close` is plain, and fixed seats stay open.** `close` on the producer, director or writer now
  refuses with `the <role> is a fixed seat — use restart, or finish the studio`, and on an actor
  that is not held with `the <role> has nothing to close — it closes with its task`. No more
  `role '...' is not held` jargon.
- **Stopping the stage moved to the machine's menu.** `Stop stage…` is gone
  from every studio's context menu: a stage is the scheduler of a whole
  machine, so stopping it halts every studio there while running roles and the
  ledger keep going. The machine row's menu now lists `Stop the stage…` right
  after `Restart the stage` while the stage runs, and its confirm names the
  machine and says the stop is machine-wide. A studio keeps `Start stage` while
  the stage is down, the one stage row that unblocks it.

## 0.3.0 — 2026-11-20

This release gives every machine its own `backlot` version, a machine menu that
installs and upgrades it, and a stage that survives failure — bounded git
calls, studio `prune`, producer alerts, rate-limit and connection-error
recovery, `stage watch --restart` and `stage service`. The ledger moves to
schema v1 with `studio migrate`, D17a hardening and factual usage and cost, and
casting gains a factual `cast --suggest` advisor and an experimental mode.

### Added

- **Factual casting advisor (L3).** `backlot cast --task <id> --suggest [--json]`
  lays the studio's `[[candidates]]` beside their cross-studio actor records for
  the task's kind: task and delivery counts, first-delivery outcomes, defects,
  stage checks, upstream changes, takeovers, final outcomes, wall time and
  usage — in declaration order, with `(not enough data: n/5)` and
  `(no history for '<kind>')` notices where the history is thin or absent.
  Matching tolerates runner-version differences and prints
  `[matched across runner versions]` when it applies. There is no score, rank
  or automatic pick (D8) — the director still casts with `--actor` and
  `--reason`. `backlot records --kind <task_kind>` filters the record view by
  task kind.
- **Experimental production mode (R14).** `mode = "experimental"` is a
  first-class studio mode: `backlot studio new --mode standard|experimental`
  overrides the cast file's `mode` (a bad value is a usage error), the
  `--interactive` wizard asks for the mode and the New Studio dialog's step 2
  toggles it. `backlot status` prints `[experimental]` on the studio header and
  the dock/sheet carry an `exp` badge — standard studios and `--plain` are
  unchanged. Each role's prompt gains a research-level appendix only in this
  mode (hypotheses, competing variants, honest negative findings), and an
  experimental studio may create a task with no recorded requirement for
  direct-to-task exploration.
- **Rate limits are recognized on reporting cores.** A terminal whose status
  reads `done`, `idle` or `waiting` — Devin's rate limit reports `done` — now
  has its fresh screen tail read like a silent core's, so Devin's
  `Reached free model rate limit … reset in 54 minutes` and Claude Code's
  measured screens raise `rate limited` instead of waiting for `stall_limit_s`.
  A `working` terminal is never matched, and an `error` keeps its existing
  message-then-screen order. `hit your limit`, `session limit`, `weekly limit`
  and `monthly limit` are recognized words.
- **A weekly or monthly quota escalates at once.** Limit text naming a weekly
  or monthly limit raises `rate limited` with `needs the user` immediately —
  no three futile `continue` retries — while a `rate_pace` sentinel keeps a
  cleared attention from re-raising on the same banner, and the banner going
  clears `resumed`.
- **Connection errors are recognized and retried.** Devin stops on
  `Connection error` until sent a short message; the stage now raises its own
  `connection error` attention, sends `continue` after 15 seconds, and after
  three failed attempts escalates `needs the user`. A rate limit on the same
  sample wins, and a reporting core's bare `agent error` is suppressed while
  the connection error holds. The banner disappearing clears `resumed`.
- `backlot stage watch --restart` supervises the stage: a dead
  `backlot-stage` is started again through the same idempotent path as
  `stage start`, under a bounded budget (five starts in ten minutes, an
  exponential 2→4→8→16→30 s backoff, reset after a stable minute), and pauses
  once per episode when the budget is spent. A dead core is reconnected with a
  2→5→15→30 s backoff, announcing the edge once, and the stage is checked
  again immediately. `stage watch` without `--restart` is unchanged.
- `backlot stage service [--print | --write] [--session <s>]` renders a
  systemd `--user` unit (`backlot-stage.service`, or
  `backlot-stage-<session>.service`) that runs `stage watch --restart`;
  `--write` installs it under `${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/`
  and never invokes `systemctl`. Working roles are refused, `--print --write`
  is a usage error, and `--remote` is refused because a user unit runs on the
  local host.
- **Every machine shows its `backlot` version.** The stage publishes
  `backlot_version` in its `backlot/1` document, so a machine whose stage runs
  answers for itself; machines without a stage (or an older stage doc) are
  probed once — `command -v`, then a login-shell lookup, then `~/.local/bin` —
  and cached for six hours, on connect, on an offline → online return, and
  after an install. In studio mode the expanded sidebar's machine rows carry a
  second line: `hc <v>` (the endpoint's core version, dropped first at narrow
  widths) plus `backlot <v>`, an accent `↑<latest>` when the machine is behind
  the known release, `no backlot`, or a dim pending/error word. `--plain`
  keeps Herdr's one-line rows untouched.
- **The machine row has its own menu.** Right-click (or the launcher) on a
  machine offers only what is valid there: `Install backlot` when it is
  missing, `Upgrade backlot to v<latest>` when it is behind, `Start`/`Restart
  the stage` on the stage's state, `New studio here` when a `backlot` can
  answer, and the endpoint ops (`Connect`/`Rename`/`Remove machine`, `Add
  machine` on the local row). An unreachable machine dims the command rows —
  the endpoint ops stay live as the repair path — and `Ctrl+B ?` lists the
  same actions in a `machines` group when any apply.
- **Install and upgrade run on the machine.** The menu's install/upgrade first
  probes the target's `backlot` path and environment read-only; a binary
  managed by mise, Homebrew, Nix, cargo or a dev `target/` build is refused
  with the channel's own command — never an `install.sh` over a package
  manager's file. Otherwise a popup terminal opens on that machine
  (`terminal.run on: <machine>` remotely) running the official installer with
  `BACKLOT_SKIP_CORE=1` (hc is never touched), a semver-validated
  `BACKLOT_VERSION=v<latest>` pin and a shell-quoted `BACKLOT_INSTALL_DIR`.
  Closing the popup invalidates the located-path and version caches and
  re-probes; an upgraded machine whose stage was running is restarted —
  `stage stop` then `stage start` through the action tracker, and the ledger
  replays so no studio state is lost. The `stage not running` dock rows are
  now clickable too: Enter or a click starts that machine's stage.
- `backlot studio prune [<studio> | --all-finished] [--dry-run] [--force]` reaps a finished
  studio's worktrees and `backlot/<studio>/*` branches. A live studio is refused (exit 2);
  without `--force` a dirty worktree is kept and branches go only through `git branch -d`, so
  unmerged work is never lost. `--dry-run` reads git and prints the plan. The ledger,
  `reports/`, `messages/` and `attention/` are never removed, so `backlot records` and
  `backlot status` keep the full history.
- A producer that stalls or cannot resume now tells a live director once that it cannot restart
  the producer and only the user or Hollywood can intervene. `backlot status` and
  `status --all` lead the studio block with a `producer alert:` line, and Hollywood's notice
  names the producer outright (`producer stalled` / `producer cannot resume — needs attention`).
- **Ledger schema versioning and migration.** Every studio and Hollywood event now carries
  `v: 1`; unversioned lines still load as `v: 1`, and a `v` newer than the binary refuses
  with a clear "upgrade backlot" error. `backlot_model::migrate` is a pure step-by-step
  pipeline ready for future versions, and `backlot studio migrate
  [<studio> | --all] [--dry-run]` rewrites a log in place — backup kept, atomic rename,
  replay-verified — while a current log is a no-op.
- **Runner-reported usage and cost.** `backlot deliver` accepts `--tokens-in`,
  `--tokens-out`, `--cache-read-tokens` and `--cost-usd` (parsed to exact integer
  micro-dollars), recorded as an optional `usage` object on `task.delivered`. The sums are
  factual only — `StudioState`, `ActorRecord` and the `backlot/1` summary carry totals, and
  `backlot status`, `backlot records`, the studio dock (`∑ 12.4k/3.1k tok · $0.08`) and the
  studio sheet show them only while a counter is non-zero. No score, per D8; `--plain` is
  unchanged.

### Changed

- Synced with hc-tui v0.1.16: the agents list follows the focused pane, so a
  tab, workspace or core-driven focus change scrolls the focused agent row
  into view (hc-tui #53).
- Every stage `git` call is bounded at 60 seconds. A hung git is spawned in its own process
  group, gets SIGTERM then SIGKILL (one second later), is reaped, and surfaces
  `git timed out after <n>s` instead of blocking the stage tick for every studio.

### Security

- **D17a boundary hardening.** A permission prompt whose block reaches for `BACKLOT_`
  reads/`unset`/`export`/`declare`, `env -u`/`--unset`, `/proc/*/environ` reads or
  `env`/`printenv` dumps coupled with secret/`.env` paths is now flagged `needs_user`
  alongside the existing `env -i`/`--ignore-environment` checks. `report show --file`
  rejects NUL bytes and keeps its canonicalized-target containment; studio and card
  identifiers are validated before any path or argv is built (including `..` draft
  escapes and leading `-`), and the client's action runner refuses argv or machine
  values carrying control bytes.

## 0.2.4 — 2026-11-19

### Added

- **The studio dock is the unified inspection surface.** `Ctrl+B y` still opens
  it, but the panel is now the one place a studio's people, tasks and
  deliveries are visible and inspectable. Each studio block carries a health
  glyph (`●` live, `◌` stage stopped, `×` offline or ledger error, `✓`
  finished), `r<version> · <done>/<total>` progress and a `!<waiting>` count;
  the owed-step line names the role the step is owed to (`→ deliver t1 ·
  actor-a`) instead of the raw ledger key. People rows show the `USER` badge
  and the read-only `dir` tag on director-owned prompts, and a `[y/d/p]` cue
  line on user-owned ones. Tasks with no live actor get their own rows —
  uncast, dependency-gated, paused, at rework cap or blocked, and accepted —
  and accepted tasks fold under `Space` when there are six or more. `Space` on
  a person or task opens a three-line drawer; on a studio header it folds the
  block. The dock's width is fixed (38 columns at 160+, 36 at 100+, 28 under),
  it sits beside the panes while they keep 44 columns and overlays the pane
  surface below that; `Esc` unfocuses it beside the panes (borders mute,
  `Ctrl+B y` refocuses, `q`/`Ctrl+B Y`/`×` closes) and steps back over an
  overlay — to the 16-column strip when it fits, else closed — with the footer
  reading `esc back`. The collapsed strip shows health, a short studio/machine
  label and the active or blocked roles.
- **The `v` Task & Delivery Sheet.** `v` on a dock row opens a centered modal —
  inside the pane surface, never over a beside dock — with three tabs: Overview
  & Casts (acceptance, dependency chain, every cast), Deliveries & Reviews
  (commit range, actor-reported and stage-run check exit codes and durations,
  verdicts and findings) and Actor Records. The summary paints at once while
  `status --json` and `records --json` load asynchronously on the studio's own
  machine; `o` streams a delivery report or check log, locally or through
  `backlot report show` remotely.
- `backlot report show --studio <s> --file <relpath>` streams a studio-relative
  file under `reports/`, `checks/`, `attention/` or `requirements/` to stdout
  — `..`, absolute paths and symlinks that leave the studio are rejected, and
  the stream is capped at 1 MiB.
- **The dock's keys.** `Enter` focuses a live terminal (on a closed person it
  reopens a resumable or fixed seat through the action tracker; `o` does the
  same for a resumable one), `p` peeks,
  `y`/`d` answer a user-owned prompt, `+`/`-` set a task's priority, `r`/`f`
  run the stage-start and studio-finish actions, `c` collapses, `q` closes,
  `?` opens help, and `m` opens the row's context menu.
- **Studio context menus everywhere.** `m` on a dock or Call Sheet row,
  right-click on a dock row, a Call Sheet row, a sidebar cast row or the
  studio header, and `Ctrl+B m` from a focused pane (a role pane's role menu,
  a shell pane's studio menu) all open the same menu for that target —
  focus/peek/sheet navigation, prompt answers (the D9 director override goes
  through a confirm), task verbs, tells, stage and finish. Items a press
  cannot run are dimmed with their reason or hidden, the menu clamps inside
  the screen (`min(34, cols - 4)`), and each item's shown key activates it.
- **The native studio dialogs.** Menu `…` items open a one-line reason field
  (pause/resume/abandon/takeover; card cancel and studio finish keep the
  reason optional), a confirm card (close a role, stop the stage, clear
  stale attention, answer a director-routed prompt yourself), the four-row
  Tell editor (`tell <role> --text`), and the Revise editor prefilled from
  `requirements/v<n>.md` (`Ctrl+E` rewrites it in `$EDITOR` locally; a remote
  studio prefills through `backlot report show` and submits `req revise
  --stdin` over `terminal.run`). `Esc` cancels, `Enter`/`y` submits, and
  dialogs center in the modal band beside the dock.
- **One action lifecycle.** Every `backlot` call the TUI makes — dock keys,
  Call Sheet rows, menus and dialogs — runs through the ActionTracker: the
  target row spins `⠋ <verb>…` while it runs (a repeat of the same command
  waits), a success toast holds 3.5 s, and a failure card holds 8 s with the
  first `stderr` line, always naming a remote machine (`host-b: paused task
  t1` / `host-b failed: …`). `C` or `copy cmd` writes the exact command —
  `ssh <machine> -- backlot …` for a remote studio — to the clipboard
  through OSC 52.
- `backlot stage stop [--session <s>] [--remote <t>]` ends the stage's
  terminal gracefully: `stage stopped`, or `stage already stopped` when no
  stage is up.
- `backlot tell <role>` and `backlot req revise` take `--text <msg>` /
  `--stdin` alongside `--file` — exactly one source each, empty text
  refused.
- The `Ctrl+B ?` help gains a `studio dock (open)` group; dialogs (the sheet,
  the New Studio dialog, help) share one geometry and center inside the pane
  surface, so no dialog ever crosses an open dock's border.

- **The native New Studio dialog.** Every studio-mode new-studio entry —
  `Ctrl+B N` over a studio, `n` on the opening page or in the Call Sheet, the
  `+ new studio` frame (a click now opens it), and the sidebar's
  `new · <machine>` with that machine preselected — opens a four-step overlay
  in the client instead of the cooked-stdin wizard popup: **1 Machine & Repo**
  (Local plus every attached machine, probed for reachability and
  `backlot --version`, `Ctrl+R` re-checks; the repository browser has a
  breadcrumb, a `/` filter and `→`/`←` descend/ascend), **2 ID & Title** (live
  validation and a duplicate check against that machine's studios), **3 Cast**
  (per-role runner/model/effort cycled among what the target machine detected,
  actor candidates added with `a` and removed with `x`, `Ctrl+E` edits the
  generated cast.toml in `$EDITOR`), **4 Check & Start** (`studio new
  --dry-run`, then `Enter` creates on the target machine and optionally starts
  its stage, after which the new producer's terminal takes focus). `Esc` steps
  back through the steps and then closes; `Ctrl+C` cancels from any step. A
  studio can now be created on any attached machine: every question is answered
  by running `backlot … --json` there over `terminal.run`, remote repository
  paths are never checked against the local disk, and the generated cast
  travels on stdin (`studio new --cast -`) so no file is left behind. In a
  terminal, `backlot studio new --interactive` still asks the same questions.
- `backlot repos --json [--from <dir>]` lists a directory's entries for the
  dialog — each classified `git_ready`, `git_empty` or `dir`, with the studio
  that uses it — defaulting to `$HOME`.
- `backlot runners --json` prints the runner detection as JSON, with the
  models and efforts backlot knows per runner.
- **`Ctrl+B ?` is the studio action launcher.** In studio mode the help
  overlay keeps Herdr's keybind reference and gains runnable rows: a
  `waiting on you` group first (your prompts, stopped stages, Hollywood
  cards and studios ready to finish), then `studio & task actions` and
  `hollywood`, then Herdr's own sections. `Enter` on a runnable row runs
  the action through the same context-menu path a right-click uses —
  opening a compact target picker or the S3 reason dialog when a target is
  needed — and `Enter` on a reference row focuses its surface. `/` filters
  (`/pause` finds `Pause task…`), the glyph legend stays pinned, and the
  sidebar's `menu` button opens the overlay. With no studios and no
  `[hollywood]` — or under `--plain` — the list stays Herdr's own,
  cell-identical.
- **Every studio surface answers the mouse.** Call Sheet rows select and
  act like `Enter`, chips run their action, the `tell hollywood` line
  opens for editing on click, and the bar's scrollbar drags while the
  wheel scrolls rows vertically or the frame strip horizontally;
  right-click on the title or a row opens its S3 menu. Clicking outside
  the expanded bar collapses it to the lot pill and hands the keys to the
  pane underneath. The lot pill's left-click toggles the bar and its
  right-click opens the studio header's menu; studio header clicks focus
  the studio; sidebar cast rows focus their person and the `others` row
  expands in place. In the dock, left-click selects and activates,
  right-click claims the dock's keys and opens the row menu, the scrollbar
  clicks, drags and wheels, and dragging the left border resizes the dock
  between 28 and 48 columns. Every path that opens an overlay or selects a
  row claims the keys for that surface; every path that focuses a pane
  gives them back.

### Changed

- **A tab switch keeps its screen, and a cold open has more history.** A cold
  attach asks the core for 5000 lines instead of 200, every pane's VT takes the
  10 MB scrollback budget, and switching back to a tab continues the VT it left
  instead of replaying history — about one screen on the wire instead of 5000
  lines. `[advanced] attach_history_lines` (default 5000, clamped at 50000)
  and `[advanced] scrollback_limit_bytes` (default 10000000) tune both. A
  resumed attach, a changed terminal, an evicted observer or a screen that
  never arrives fall back to a cold open with full history. The studio's role
  terminals get the same cold open and the same warm handover.
- **The expanded Hollywood bar is the Call Sheet.** One list of everything
  waiting on the user across every machine — user-owned prompts first, then
  stopped stages and offline machines with live studios, then open cards, then
  studios ready to finish — each row answered from the bar with keys: `y`/`d`/`p`
  on a prompt, `r` on a stage, `a`/`x`/`s` on a card, `f` with an inline `y/n`
  confirm on a ready studio, `i` for `tell hollywood`, `?` for help. Remote
  prompt, stage and finish actions run on their own machine; cards and `tell`
  run on the local core. Clicks select; activation stays on the keys.
- Frames carry their own machine's stage and connectivity, and a
  machine-qualified label (`beta-tools · host-b`) that truncates the machine
  before the id. Under height pressure the frames fold into a one-row chip
  strip, details and the headline go before the waiting rows do, and the list
  scrolls with a `i/N` marker.
- The summary document gains `attention_seq`/`attention_detail` on roles and
  `tasks_done`/`tasks_total` on studios — additive, `backlot/1` unchanged.
- `x` in the expanded bar is the card cancel; `Esc` or the toggle collapses.

### Fixed

- A program that redraws with synchronized output (`CSI ? 2026 h` … `l`, as
  Antigravity CLI and Claude Code do) no longer flickers: a frame's bytes are
  held until it closes, bounded at one second and 256 KiB, so the pane never
  paints a half-written line or a cursor in the middle of the old text.

## 0.2.3 — 2026-11-18

### Added

- The in-client update, on backlot's own release: `prefix+u` (or a click on
  the `↑v…` hint) opens the update card with the release notes of every newer
  release, `↵ update` runs backlot's `install.sh` for the latest release,
  verifies `backlot --version`, and `↵ restart` re-executes the installed
  binary in place. A package-managed or dev build is refused with its own
  command, and `BACKLOT_INSTALL_DIR` names another directory.
- A running-version badge in the sidebar header (and in the mobile header),
  with an accent `↑v…` hint for a newer release and a green `↻v…` once an
  install waits for its restart. `BACKLOT_NO_UPDATE_CHECK=1` still opts out.
- `◌ waiting` for an agent whose own turn is quiet while work it started is
  still running.
- The sidebar and panel chrome the user changed by hand — width, the
  spaces/agents split, collapse state, the agent-panel sort — is remembered
  per endpoint across restarts.
- An opt-in diagnostics snapshot.

### Changed

- **Studio workspaces drop the tab bar.** A one-row studio header
  (`studio › role t1 ◐ ↑`) takes its place. `Alt+↑/↓` switch studios, and `Alt+←/→` step
  through the cast. Elsewhere Herdr's tab keys apply. Other workspaces keep Herdr's tab bar.
- **The lot pill** (`✦ N · !U you · C card`) replaces the floating collapsed
  strip. It turns red when something waits on you. The Hollywood bar starts
  collapsed (`[hollywood] start`).
- **One glyph and colour vocabulary** across the panel, the cast sidebar and
  Hollywood. `idle` is a grey `○`, and only `working` animates.
- **Panel selection** starts on the first actionable row. `j`/`k` skip
  dividers. The highlight stays inside the block's borders and hides while the
  panel is unfocused. Hints never cut a word.
- **`Ctrl+B ?` in studio mode** leads with backlot's sections. The glyph legend
  is pinned above the footer.
- **Settings:** a `studio` tab with call-sheet start, direct `Alt+Y`, dock
  width and the overseer. An unset overseer shows the setup command.
- The agent panel's default sort is `priority` (waiting first), and a sort
  the user picked is remembered.
- Official `hc` 0.1.21 is the tested core; older 0.1.x cores keep working,
  with each missing capability switched off. The pinned test core and the
  schema fixture move with it, and the fork's client contract is linked from
  the README and [core compatibility](docs/compatibility.md).
- The studio keeps naming the `backlot` document in exactly one place
  (`WatchParams.documents`) and names no documents in `events.subscribe`:
  on 0.1.21 and later cores that would silence terminal events.
- Image paste over SSH sends acknowledged pieces when the core advertises
  `put_chunks`, and one `terminal.put` otherwise.

### Fixed

- The studio cast stays in the sidebar when the core has several machines.
- A `cancelled` `terminal.send` is a refusal: the stage and the client both
  say nothing was typed, the message stays queued, and a timed-out send never
  reads as "not typed" (the core may still type it).
- Pane output follows the tail when a key is pressed (not row 0), attaches
  release their call registrations when they close early, and a narrow mobile
  header keeps the studio's name before the update hint takes its cells.
- The parity gate compares again: herdr's own agent-panel sort in the
  reference config, a one-shot popup pin, one fixture directory for both
  clients, the fixture's cursor shape, and exact-cell known differences with
  their reasons.

