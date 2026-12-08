# Single backlot server (`backlot server`)

`backlot server` runs one machine-wide backlot daemon under `~/.local/state/backlot/server/`
instead of one per-core `backlot-stage` daemon per `hc` session. It runs the same supervisor loop
under a dedicated `hc` session (default `--session backlot`) and holds an exclusive OS lock so no
second local `backlot-server` or legacy `backlot-stage` runs alongside it.

## State directory and lock

- Server state lives at `$XDG_STATE_HOME/backlot/server/` (default `~/.local/state/backlot/server/`),
  or `BACKLOT_STATE_DIR` when explicitly set:
  `studios/`, `hollywood/`, `archive/`, `config.toml`, `live.json`, `accounts.json`, `server.lock`, and `server-lease.json`.
- `backlot server run` acquires `server.lock` with `flock(2)` and maintains a liveness lease
  (`server-lease.json`, renewed every 5 s while active). On a crash, the OS releases the `flock`,
  so a stale `server-lease.json` never blocks restart.
- The server also publishes the same lease on its core as the `backlot-lease` document (session,
  pid, renewal time and a 20 s TTL), written at start and on every 5 s renewal. On `SIGTERM` or
  `SIGINT` it writes a zero TTL to both the file and the document before it exits, so clients see
  the stop at once instead of after the TTL.
- `backlot studio new` is local-only in Phase 1; passing `--remote` refuses:
  - `"remote studio placement is Phase 2; create studios on the server host"`

## Running and controlling the server

Run directly in the foreground (used interactively or by systemd — does not require `BACKLOT_STAGE=1`):

```sh
backlot server run --session backlot
```

Or manage it inside an `hc` session (mirroring `backlot stage start|stop`, defaulting to `--session backlot`):

```sh
backlot server start --session backlot
backlot server stop --session backlot
```

While `backlot-server` is running on a machine:

- A second `backlot server run` (in any `--session`) refuses with one line naming the running
  server and session:
  - `"backlot-server is already running (--session backlot, pid <pid>)"`
- `backlot stage start` or `backlot stage run` in any local session refuses with one line naming
  `backlot-server` and its session:
  - `"backlot-server is already running (--session backlot); cannot start backlot-stage"`

### Event-stream drain and resilience

Both `backlot-server` and `backlot-stage` continuously run `events.subscribe`, `sub.recv()`, and
reconnect backoff on a dedicated OS thread (`backlot-events`) with its own current-thread Tokio
runtime, sharing coalesced wake flags (`WakeFlags`) and stream transitions with the main daemon loop.
Because the daemon's own loop uses `link::runtime()` (`new_current_thread`) and executes synchronous
role-start work (such as git work-area setup, runner `--version` probes, and prompt prep), running
the subscriber on its own OS thread and reactor prevents synchronous stalls (> 30 s) from blocking
socket reads and tripping the `hc` core's 30 s subscriber write timeout.

- Any single supervisor step exceeding 10 s logs one `"slow step: <N.N>s"` diagnostic line in the
  stage log.
- If the core event stream drops anyway, the `backlot-events` thread signals the transition so the
  daemon logs once and polls every tick while the thread backs off (`1 s`, `2 s`, `4 s`, `8 s`,
  `16 s`, capped at `30 s`) to reopen `events.subscribe`, exiting cleanly on handle drop and stopping
  the daemon only if the core RPC calls themselves fail.

### Client start of a stopped server

A machine's server or stage counts as running while its `backlot-server` / `backlot-stage`
terminal is live, or while its core holds an unexpired `backlot-lease` (on this machine's own core,
also only while that session holds `server.lock`). The lease covers a server that systemd runs
outside any terminal. A missing, malformed or expired lease, a TTL above 60 s, or a renewal time
more than 5 s in the client's future counts as not running. After a `SIGKILL` the lease simply
runs out: an idle client redraws when it does, within about 20 s, and a local client sees the
released `server.lock` at its next redraw.

When `hc-tui` connects to a local or remote machine (`--remote`) whose server or stage is not
running, it checks that core's state directory for `server-pointer.json`
(locally on disk, and over `machine.exec` for connected remote machines). On a server-managed core:

- The Call Sheet, Lot, Strip, Opening Card, menus, notifications, and stopped toast label the
  outage as server-stopped (`SERVER STOPPED <machine>`, `server down [s]`,
  `server stopped · s start`, `Start the server` / `Start server`, `[s] start server`).
- Pressing `s` (or choosing the menu/toast action) runs
  `backlot server start --session <session>` using the `session` recorded in
  `server-pointer.json` (forwarding `--remote <target>` for a remote machine), instead of
  `backlot stage start`, even when `backlot-cat` is present (`server_mode`). Plain cores without
  `server-pointer.json` keep `STAGE STOPPED` / `stage start`.

## Studio operations from a client

A client on another machine (`--server host-a[/backlot]`, `BACKLOT_SERVER`, or `[client]` in
`~/.config/backlot/config.toml`) starts and ends studios on the hub over the same
`plugin.backlot.req` -> `plugin.backlot.res` queue as the other person verbs:

- `studio new` sends the cast and the first message as content; the hub parses them and
  canonicalizes `--repo` against its own filesystem, so a client path is never resolved
  locally. `studio new --interactive` stays on the machine whose terminal it uses.
  `--kind <k>` travels on the same request, so `--server … studio new --kind fix` records the
  kind on `studio.created` exactly as it would run on the host.
- `studio kind --kind <k> --reason <r>` travels the same way: the request carries the declared
  caller, and the hub applies the host's own role and reason rules — you and the producer may
  record it; another role is refused over the server just as on the host.
- `studio finish` is the person's verb; the queue's caller is `user`.
- `studio delete` and `studio prune` are reviewed. Their dry run (also over the queue)
  returns `{ report, confirm_token }` where `confirm_token = sha256(canonical JSON of the
  report)`. The commit must carry that token; a missing token refuses with
  `confirm this from a dry run first`, and a report that changed between review and commit
  refuses with `the studio changed since you reviewed it; run it again`. `studio restore`
  needs the token when its dry run would rename the copy.
- `repos` and `runners` answer from the hub, which is what the New Studio dialog's folder and
  runner Steps browse and list.
- `studio cast show` answers from the hub — the effective cast as a cast file (or the settings
  with `--json`) — so the client's `Edit cast…` and an off-hub `backlot studio cast show` see the
  hub's cast, not a local copy.
- `studio cast set` sends the cast file as **content**; the hub stages it to a temp file and parses
  it with `studio new`'s own rules. A `--dry-run` returns the diff and records nothing. A fixed role
  whose identity the file moves is recast on the hub in the same apply. `recast` on an actor key
  travels the same way. A role terminal stays refused: the queue's caller is the person.

The hub-local CLI keeps writing the ledger directly, with no token. Remote studio *placement*
(`--remote` on `studio new`) is still Phase 2 and refuses as before.

## Machine studios (B4)

The end goal of B4 (0.6.0) is a studio whose repository and roles live on another machine while
its ledger stays on the hub. Slices 2–9 are implemented; B4 is complete.

What works after this slice:

- `backlot studio new --machine host-b …` records the machine on `studio.created`. The reduced
  studio config, `backlot status` (a `machine host-b` line) and the `backlot` summary document all
  carry it. A studio created without `--machine`, and every ledger written before B4, has no
  machine and behaves exactly as before.
- A machine studio's role terminals launch on that machine: the stage sends
  `terminal.run{on: "host-b"}` and records the machine-qualified address the core answers
  (`host-b/t7`). Every later call — `terminal.read`, `send`, `keys`, `label`, `kill`, `rm`, `keep`
  — addresses that qualified terminal, so a screen sample, a send or a kill reaches host-b.
- **Git and work areas run on the machine (slice 3).** On the first `ensure` the stage finds the
  machine's state dir with one `machine.exec` (`${XDG_STATE_HOME:-$HOME/.local/state}` through
  `sh -c`), records the studio's base — `<that>/backlot/remote/<studio>/` — on the hub as
  `studio.worker`, and replays the same path without calling the machine again. It makes a clean
  clone of `--repo` (a path on the machine or a git URL) into `<base>/repo` once, and lays
  `work/integration` and `work/<task>` under the base through `machine.exec{on}`. Every git call
  — `paths`, `range`, `prune`/`delete`, the work-area probe — runs on the machine, and the role's
  `terminal.run` gets the machine work-area path as `cwd`. An existing clone is reused; a
  non-git directory there is refused, never removed.
- **Liveness on the machine (slice 3).** A machine role's `WorkArea` source is the machine's own
  `git status --porcelain` hash (and `HEAD`); with no `.git/index` mtime over the wire, the status
  hash alone can move the source and clear a stall.
- **Role files live on the machine (slice 4).** A machine role's dir is `<base>/roles/<role>/`, and
  every file the stage writes for it lands there through `file.write{on}`: the runner prep
  (`agy`, `cmd`, `cline`, `devin`, `cursor`), the hook settings/signals file, and the guard shims
  and git hooks. `create_dir_all` is a `machine.exec mkdir -p`, and an executable is `file.write`
  then `machine.exec chmod 0755` (a `file.write` carries no mode). The shims and hook commands name
  the machine's shared `<state>/backlot/remote/bin/backlot` (beside `…/remote/<studio>/`,
  installed in slice 8). The prompt file is rendered on the
  hub and written to the machine role dir, its first line naming the machine path.
- **The studio mirror (slice 4).** A small read-only mirror at `<base>/studio/` holds only the
  studio files a machine role is pointed at: whenever the stage gives the role a path under the hub
  studio dir — the prompt's requirement/design/acceptance/repo-notes fields, a delivered message or
  report, the digest, the 0.5.1 prompt-changed notice — it first copies that file to the same
  relative path under the mirror, then names the mirror path. Never the whole studio dir, never
  `events.jsonl`, never state or credentials. The hub stays the single source of truth; the mirror
  is overwritten, never read back.
- **Signals from the machine (slice 4).** A machine role's `signals.jsonl` is read through
  `machine.exec ["tail", "-c", "16384", <file>]`, which keeps the hub's exact 16 KB byte window
  (`file.read` is line-windowed). A missing file is empty, and a timed-out or truncated read keeps
  the last known tail — never a false `working`.
- **The clone source (slice 4).** A machine studio binds a hub path, so the stage resolves the
  clone source on the hub first: a URL is used as given, a hub git repository becomes its
  `remote.origin.url`, and a hub repository with no origin is refused with a clear line. An
  existing clone is reused only when the target is a repository's **own** top level
  (`rev-parse --show-toplevel` equals the target) — `--is-inside-work-tree` alone is true for an
  empty `<base>/repo` under a parent repository and is no longer enough.
- **A machine role writes its ledger through its own documents (slice 5).** At each machine-role
  launch and resume the stage makes a fresh random token (128 bits, hex) and puts it in the role
  env as `BACKLOT_ROLE_TOKEN`. `<rid>` is the first twelve hex characters of `sha256(token)`; the
  role's documents are `bl.r.<rid>` (requests) and `bl.a.<rid>` (answers) — both inside the core's
  name rule. Only `<rid>` is kept on the hub, in `<studio dir>/role-docs.json` (mode 0600) with the
  role, terminal address and launch seq; the token itself never appears in the ledger, the summary,
  `status`, a message, a log line or a document. A restarted stage rebuilds the record from that
  file, so roles that are already running are still recognised.
  - When `BACKLOT_ROLE_TOKEN` is set, `backlot deliver|progress|tell|ask|block|review|finding|task|
    cast|report|card show|status|records|msg show` builds the same request the verb would execute
    locally, CAS-appends it to `bl.r.<rid>` on the **local** core (the machine's own, pinned by
    `HC_SESSION`/`HC_SOCKET`), and waits for the matching answer in `bl.a.<rid>`. A body
    (`--report`/`--file`/`--text`) travels as text inside the request, read on the machine and capped
    at 256 KiB; a bigger one is refused on the role side before anything is written. The read verbs
    print the hub's answer verbatim, JSON included. A timeout says *"hub unreachable; the action
    will be recorded when the line returns"* (exit code `75`) and never pretends success. Person-only
    verbs are refused before any request
    is built, exactly as the hub refuses them.
  - **Every other ledger verb a role's prompt tells it to run travels the same way (slice 5b).**
    Along with `ask --run` (slice 7), a machine role's `design open|write|supplement|note|next|show`,
    `decide`, `req revise`, `plan request`, `plan publish`, `dispatch`, `halt`, `resume`,
    `repo-note propose`, `priority`, `correct`, `close`, `reopen`, `attention clear` and
    `report show` are `RoleAction` variants too, built on the machine and run on the hub through the
    same code path the local verb uses — the extra steps the local CLI does around the append (a
    `design write`'s question/checks preflight, `decide`'s recipient expansion and body formatting,
    a `plan publish`'s or `dispatch`'s file copy) run on the hub. Every `--file` body (and any file a
    verb reads, like `plan publish`'s plan) is read on the machine and travels inside the request
    under the same 256 KiB per-body cap. **Each file body carries its source basename**, so a copy
    the verb records keeps the name and extension the role chose — `plan publish --file
    /tmp/acme-v2-plan.md` records `plan/<seq>-plan-acme-v2-plan.md` on the hub, as it would locally;
    the hub stages the body in a fresh mode-0700 temp directory under exactly that leaf. A
    `--text`/`--stdin` body carries no name and stages under the local `backlot-body-…txt` name. The
    basename is checked on both sides (`valid_body_name`: a bare leaf, no `/`, no `..`, no control
    character, at most 200 characters) — a hand-built request naming anything else is refused on the
    hub before a file is written. A verb that needs several files (`design write --questions-file`/
    `--checks-file`) carries a small `{name, text}` body map. A verb whose file argument reads a
    directory, or a path that only makes sense on the hub, is refused on the machine with a clear
    line. `design show` and `report show` print the hub's answer verbatim.
  - The stage reads each issued role's `bl.r.<rid>` with one `doc.get{on: <machine>}` per role per
    tick (the mirrored `events.subscribe` doc event wakes nothing sooner and carries no value or
    writer, and the value must be re-fetched with `doc.get{on}` anyway). It runs the request through
    the same code path the local verb uses, as that role — identity from the rid record, never from
    the request body; the event's `by` shows the role plus `via: "doc"` — and writes the answer to
    `bl.a.<rid>`. A duplicate request id is answered again but never appended twice; an expired one
    is refused (`validate_timestamp`); only rids the stage itself issued are read. The deliver/cast
    gate runs on the hub with the studio's `RemoteGit`, so a machine studio's range is resolved on
    the machine. A hub role has no token and keeps the local `BACKLOT_STATE_DIR` append — no `doc.*`
    traffic is made for its roles.
- **Requests prove they hold the token (slice 6).**
  - At launch and resume, the stage derives a 32-byte verification key
    `k = HMAC-SHA256(token, "backlot-role-v1")` and stores **only `k`** (never the token) in
    `<studio dir>/role-docs.json`, enforced mode `0600`.
  - The role derives the same `k` from `BACKLOT_ROLE_TOKEN` and signs every `RoleEnvelope` with
    `mac = HMAC-SHA256(k, canonical(req_id, ts_ms, rid, action_bytes))` over a domain-separated,
    length-prefixed encoding of `req_id`, `ts_ms`, `rid`, and canonical sorted-key JSON of `action`.
  - The hub verifies the MAC in constant time **before** parsing or executing the action; a missing
    or bad MAC is refused with a uniform ack error (`"request authentication failed"`) with nothing
    appended, without revealing whether the `rid` exists and without recording unauthenticated ids
    in the handled cache.
  - Replay protection keeps the 60 s `validate_timestamp` window and bounds the handled set per rid
    in insertion order (`64` newest stored acks, pruned after 24 h, plus a bounded 120 s
    active-window id guard if more than 64 requests arrive inside one timestamp window).
  - `hc-proto` (`doc.get`/`doc.set` and `events.subscribe` `doc` events) does not expose a document's
    writing terminal or connection, so the per-launch `k` MAC is the proof of launch ownership. A
    relaunch issues a fresh token and drops the old `rid`, so the old `rid`'s requests are ignored
    from then on; unknown `rid`s are ignored without side effects.
  - **Upgrade:** a `role-docs.json` record without `k` (from a stage started before slice 6) is
    treated as retired and its requests are ignored without side effects. Relaunching or resuming the
    role through the normal path issues a fresh token and `k`. Neither the token nor `k` ever
    appears in the ledger, the summary, `status --json`, a log line, an ack, a prompt or a document.
- **Notices name mirror paths (slice 5).** A notice body for a machine role names the mirror path of
  any saved file it points at — the permission-prompt screen (`attention/<seq>.txt`) and check logs
  (`checks/<n>.log`) — and those files are mirrored to `<base>/studio/` before the notice is
  delivered. A hub role's body is unchanged.
- `studio new --machine` is the person's own local command. It is refused over `--server`/`--remote`
  (those place studios on the hub), and a machine studio's `--repo` is resolved on the hub for now.
- **Guards, push policy, and fail-closed snapshot on the machine (slice 7).**
  - Before each launch (`act::launch`, forced before `terminal.run`) and whenever any guard input
    changes in `daemon::studio_pass` (`cast`/`push` policy, `permits`, `members`, a task's
    `readonly`/`audit` status, or `worker_dir`/`repo_root`), the hub writes one minimal
    versioned JSON snapshot (`<base>/guard.json`, `schema: 1`, carrying `seq`, zero secrets,
    tokens, or message bodies) to the machine via `file.write{on}` (resolving `worker_dir` even
    for `no_git` machine studios).
  - When `BACKLOT_ROLE_TOKEN` is non-empty and no local `events.jsonl` ledger exists for that
    studio, `guard`, `hook` (`--runner agy`), and `readonly_hook` read `<base>/guard.json`
    instead of any hub ledger. If the snapshot is missing, unreadable, or malformed, every outward
    or policy-gated action (git writes, push, `git-push`, `-C`/`--work-tree`/`--git-dir`
    redirects outside the role's work area, `gh`/`ssh`/`scp`/`rsync`/`cargo publish`/`npm publish`,
    `agy` file-write tools and `PreToolUse` shell commands, `readonly_hook` auto-allow,
    `ask --run`, and `ask --remote`) **fails closed** with a clear snapshot line, while read-only local work
    (`git status`, `--version`, `hc ls`, tests) continues unaffected. Hub roles remain unchanged.
  - Machine guard refusals (`RoleAction::GuardRefused`) post signed envelopes on `bl.r.<rid>`
    with a short 400 ms bound so local refusal is never stalled by the hub; `agy` `PreToolUse`
    always emits `deny` for machine roles even if recording fails or times out.
  - Machine role launches omit hub `BACKLOT_STATE_DIR`, `exe_dir`, `path_env`, and hub
    `[runner_env].PATH`, probe the machine's `$PATH` and `$XDG_CONFIG_HOME/backlot/config.toml`
    `[runner_env.<runner>]` via `machine.exec{on}` + `file.read{on}`, prepend
    `<base>/roles/<role>/bin` cleanly, and configure `core.hooksPath` for `<base>/roles/<role>/git-hooks`.
    That machine config's `[env_file]` dotenv files (`default`, then the runner's own key; `~/` is the
    machine's home) are read on the machine with `file.read{on}` beneath its `[runner_env]` strings, so
    a company proxy stays in one file on the machine. A missing, unreadable or malformed file is
    skipped, and no value reaches the ledger, a log or the summary.
    `studio new --machine`, `studio new --dry-run --machine`, `studio new --interactive --machine`,
    `recast`, and `studio cast set` on machine studios skip hub-local runner probing and
    `config.toml` `[runner_env]` writes.
- **`ask --run` from a machine role (slice 7).** `ask --run` validates locally against
  `<base>/guard.json`, carries `RoleAction::AskRun` over `bl.r.<rid>`, re-validates on the hub
  over `machine.exec{on}`, and records `outward.requested`. `propose_outward_async` and
  `start_outward_card_async` inspect git state, staleness, and `gh pr create` preconditions on the
  machine (`machine.exec{on}`), spawn the approved `git`/`gh` command remotely with clean
  machine env (120 s timeout), write hub `outward/c<n>.log`, record `outward.completed` +
  `card.done`/`card.failed`, and queue the role `"outward"` notice. Machine roles also participate
  in `RemoteAccess` connection cards: `<base>/guard.json` carries `remote_permits` and
  `task_candidates`, `ask --remote` travels as `RoleAction::AskRemote` over `bl.r.<rid>`, and
  applying a `RemoteAccess` card immediately syncs the updated `guard.json` onto the machine.
- **Install and version-lock `backlot` on the machine (slice 8).**
  - **One shared binary per machine:** lives at `<machine state>/backlot/remote/bin/backlot`,
    beside `…/remote/<studio>/`. Studio id `bin` is refused when `--machine` is set so studio
    folders never collide with `remote/bin`.
  - **Exact version handshake:** compares the full trimmed `backlot --version` output verbatim
    (`backlot <version> (<commit>)`, including `-dirty` or bare `backlot <version>`), returning
    `Match`, `Missing`, `Mismatch`, or `Unreachable`.
  - **`studio new --machine <m>` (`--dry-run`, `--interactive`, or create):** runs the handshake
    when the core and machine are reachable and refuses `Missing` / `Mismatch` with one line naming
    both versions and `add --install, or run: backlot machine install <machine>`. An unreachable
    machine still proceeds unless `--install` was passed.
  - **`backlot machine install <machine>` (and `studio new --machine <m> --install`):**
    - On the **same OS/arch** (`uname -sm`), streams the hub's own `current_exe()` in 4 MB chunks
      through `machine.exec{on}` stdin (`input`, probing `"ok"` first so pre-`0.1.22` cores fail
      fast) into `<dir>/backlot.new`, verifies remote SHA-256 (`sha256sum` / `shasum -a 256`),
      `chmod 755`, `--version == hub_version`, and moves `backlot.new` onto `backlot`; any
      verification failure removes `backlot.new` and keeps the existing binary.
    - On a **different OS/arch**, refuses dev/dirty hub builds and installs a matching clean release
      (`backlot <version> (<12-hex>)`) via `install.sh` (`BACKLOT_INSTALL_DIR`,
      `BACKLOT_VERSION=v<version>`, `BACKLOT_SKIP_CORE=1`), removing the binary if `--version` does
      not match the hub.
    - Re-running when already matching is a no-op. Every successful install touches
      `<hub state>/machines/<machine>.stamp` so a running stage re-checks on its next tick.
    - Person-only: denied across the role token gate, CLI gate, shell/exec guards, runner hooks, and
      skill (and omitted from Hollywood's CLI reference).
  - **Stage launch lock:** before launching any role on a machine, the stage checks and caches the
    handshake per machine (re-checking only on a new stage launch/reconnect or when the install stamp
    changes). On `Missing`/`Mismatch`, all launches on that machine wait and one studio attention
    (`machine backlot mismatch`, `needs you`) is raised naming both versions and
    `backlot machine install <machine>`, clearing as soon as the next handshake matches. An
    unreachable machine invalidates the cached handshake and pauses the machine without raising a
    mismatch.
- **A dropped hub↔machine line pauses instead of failing (slice 9).** `MachineLines` tracks per-machine
  disconnects from `terminal.list` (`MachineView.state != "connected"`) and `UNAVAILABLE` RPC
  errors on machine-targeted calls (no extra ping probes):
  - **Paused, never lost:** while `M` is down, the stage skips reconcile, relaunch, `finish_sweep`,
    relabel, `check`, `watch`/D9 screen sampling, `stall`, and `nudge` for every studio on `M`
    (keeping task actors live and unaffected local/other-machine studios running). Launches and
    git/work-area prep wait cleanly on `UNAVAILABLE` without raising `work area failed` or
    `launch refused`. Summary reports affected non-closed/non-standby roles as `state = "paused"`
    with `doing = "line to <M> down since <age>"`, `idle_since_ms = None`, and their last known
    `work` preserved; `hc-tui` Lot/Call Sheet render `paused` using the waiting glyph/tint (`◌`).
  - **Clocks & attention:** `machine line down` (`AttentionClass::Info`, `needs_user: false`) is
    raised once per non-finished studio after 60 s of disconnect (without stacking on flaps) and
    clears on reconnect naming the outage duration. All silence, stall, looping, no-progress,
    idle/nudge, and owed clocks are floored at `line_up_since` on reconnect so nothing trips
    immediately when the line returns.
  - **Queued sends & reply-lost edge case:** queued messages stay queued while down and deliver once
    in order on reconnect. If an in-flight `terminal.send` hits `UNAVAILABLE`, it leaves the message
    queued (never emitting `message.delivered`); if the send already reached the remote terminal
    before the RPC reply was dropped, reconnecting sends at most one bounded retry digest batch per
    role (seq-addressed) before settling `message.delivered`.
  - **Reconnect order:** reconnects always invalidate and re-run the slice 8 binary handshake
    first, then resume screen sampling (`watch`), then deliver queued messages, while clocks count
    from `line_up_since`.
  - **Role → hub (`bl.r.<rid>`) outages:** role CLI calls bound their document wait (`BACKLOT_ROLE_WAIT_MS`
    defaulting to the role wait timeout) and fail fast without retrying in a loop, printing
    `hub unreachable; the action will be recorded when the line returns` and exiting with code `75`
    (`EXIT_UNAVAILABLE`, distinct from refusal `1` and usage `2`). On reconnect, `role_consume`
    validates request timestamps subtracting any overlapping outage duration on that studio's
    machine from the 60 s TTL window while retaining strict replay deduplication. (Guard refusal
    events remain best-effort while disconnected and are not buffered on the machine.)

## Adopting existing `<core_id>` state

`backlot server adopt` migrates an existing per-core `~/.local/state/backlot/<core_id>/` layout
to `server/` without rewriting live git worktrees:

```sh
backlot server adopt --dry-run
backlot server adopt --stop-stages --core core-id
```

1. **Running-stage check:** if a legacy `backlot-stage` terminal is running, `adopt` refuses
   unless `--stop-stages` is passed (which stops those terminals cleanly first).
2. **Primary promotion:** moves `{studios,hollywood,archive,config.toml}` (plus `agent.env`,
   `processed-reqs.jsonl`, `repo-notes/`, `house-rules/`, `accounts.json`, `machines/` and `live.json` if
   present) from the selected `<core_id>` into `server/`, and creates relative `../server/...`
   symlinks back in `<core_id>/` so live git worktrees and pinned `BACKLOT_STATE_DIR` paths keep
   working untouched.
3. **Secondary/empty cores:** archives any other `<core_id>` directories under
   `server/adopted-<stamp>/`.
4. **Tombstones:** writes `server-pointer.json` in every retired `<core_id>/`. Future `backlot stage start`
   calls targeting that core refuse with:
   - `"managed by backlot-server (--session backlot)"`

`--dry-run` prints the planned stops, moves, symlinks, archives, and tombstones and leaves the
filesystem and running terminals untouched.

## Systemd user unit

```sh
backlot server service --print --session backlot
backlot server service --write --session backlot
```

`--write` installs `${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/backlot-server.service`
(or `backlot-server-<s>.service` when `--session` differs from `backlot`) configured with
`Restart=always`, `RestartSec=2`, and `ExecStart=<backlot> server run --session <s>`, and prints
the `systemctl --user daemon-reload` and `systemctl --user enable --now ...` commands without
running `systemctl`. The unit also sets:

- `Environment="PATH=..."`: the directory of the `backlot` binary, `~/.local/bin`, `/usr/local/bin`,
  `/usr/bin` and `/bin`, so the service finds `hc` and the agent CLIs without a login shell.
- `ExecStartPre=/usr/bin/env HC_SESSION=<s> hc server start`, which starts the session's core if it
  is not running and returns at once if it is.
- `KillMode=process`, so stopping or restarting the unit signals only the server process; anything
  else in the unit's control group, such as a check still running, is left alone.

Session names must match `[A-Za-z0-9_.-]{1,48}`. An existing unit keeps its old text until you run
`--write` again and reload systemd.
