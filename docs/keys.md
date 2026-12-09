# Keys

backlot uses Herdr's key model: press a prefix, then an action key. The default prefix is `Ctrl+B`. If you have a Herdr
config (`~/.config/herdr/config.toml`), backlot uses its prefix and bindings.

Press `Ctrl+B ?` for the full list, which you can search. It always matches your config. In
studio mode the overlay doubles as an action launcher: a `waiting on you` group comes first —
your prompts, stopped stages, Hollywood cards and studios ready to finish — then `studio & task
actions`, `hollywood`, and Herdr's own sections. Runnable rows carry a right-aligned hint; `Enter`
runs the action (through the same context-menu path a right-click uses) or opens a target picker /
reason dialog when one is needed, and pure reference rows focus their surface. `/` filters the
rows — `/pause` finds `Pause task…`. Under `--plain`, or with no studios and no `[hollywood]`, the
list is Herdr's own, unchanged.

![The key bindings overlay](images/keybinds.png)

The defaults you'll use most:

| Keys | Action |
|---|---|
| `Ctrl+B q` | Detach (`hc` keeps running) |
| `Ctrl+B w` | Navigate workspaces |
| `Ctrl+B b` | Show or hide the sidebar |
| `Ctrl+B ?` | Key bindings and the studio action launcher |
| `Ctrl+B s` | Settings |
| `Ctrl+B m` | Studio menu for the focused pane — a role pane's role menu (restart, recast, close), a shell pane's studio menu (`Edit cast…`, finish, prune, delete) |
| `Ctrl+B v`, `Ctrl+B -` | Split right, split down — a studio shell joining the focused tab |
| `Ctrl+B h/j/k/l` | Move focus |
| `Ctrl+B z` | Zoom the pane |
| `Ctrl+B r` | Resize mode |
| `Ctrl+B x` | Close the pane |
| `Ctrl+B y` | Toggle the studio panel |
| `Alt+L` | Enter the lot (`lot · N`) on the target studio's priority row (`InsideStudio`); a 2nd press enters inline `Compose`; `Esc` steps back one level |
| `Ctrl+B t` | Focus the left machines tree — `Tab` switches to Cast, `↑/↓` move, `Enter` acts like a click, `m` opens the row's menu, `Esc` returns to Terminal |
| `Ctrl+B a` | Focus the left Cast sidebar section (roles & shells of current studio) — `Tab` switches to Tree, `←/→` cycle inline action chips, `t`/`r` open targeted compose, `x` acks asks, `Esc` returns to Terminal |
| `Ctrl+G` | Lock the keyboard in bare Terminal focus (inactive when a non-terminal region or modal holds focus). Press again to unlock. |

`Ctrl+B Ctrl+B` sends a literal `Ctrl+B` to the program. Custom commands bound in your Herdr config work here too.

backlot binds no tab keys. The tab entries of your Herdr config (`new_tab`, `rename_tab`, `previous_tab`,
`next_tab`, `move_tab_previous`, `move_tab_next`, `switch_tab`, `close_tab`, `[keys.indexed] tabs`) are ignored, so
their chords reach backlot or the program. Right-click a tab for `New tab`, `Rename` and `Close`.

Settings changed with `Ctrl+B s` (status indicators, sound, toast delivery) are saved to your Herdr config, and
nothing else in that file changes. A theme picked there is saved to backlot's own config ([Theme](theme.md)). In
studio mode the overlay gains a `studio` tab — call-sheet start policy, the direct `Alt+Y` toggle, the dock width
and the Hollywood overseer (Enter opens the setup dialog — a first setup while it is unset, a prefilled
reconfigure with one) — which writes to backlot's own `config.toml`. [Runtime](runtime.md) covers the prefix,
lock and navigation in more detail.

## The left sidebar (`Tree` and `Cast`)

Only one region owns keyboard focus at a time (`FocusState`): whenever focus leaves the terminal,
the pane border mutes with `[unfocused · Esc returns]` and the bottom modebar displays
`FOCUS: <region>`.

`Ctrl+B t` (`[keys] focus_tree`) opens the sidebar if collapsed and focuses the **machines tree**
on the current workspace or machine row. `Ctrl+B a` (`[keys] focus_cast`) focuses the **Cast**
section below it (roles and studio shells of the current studio, with an indented
`runner · model · effort` line under each in-use role). Once inside either section, `Tab` /
`Shift+Tab` switches between `Tree` and `Cast`, global chords (`Alt+L`, `Alt+Y`, `Alt+PageUp/PageDown`,
`Alt+Up/Down`, `Ctrl+B y/t/a`) stay live, and `Esc` returns focus to the terminal.

While the tree owns the keys:

| Keys | Action |
|---|---|
| `↑`/`↓`, `k`/`j` | Move the highlighted row; the section scrolls to it |
| `Tab` / `Shift+Tab` | Switch focus to the Cast section |
| `←` / `→` | Collapse or expand the selected machine group |
| `Enter` | The same action a left-click runs: a workspace row focuses its terminal; a stage-down studio starts the machine's stage; a live studio with no space becomes current; the `finished (n)` fold toggles; a finished studio opens its finished-studio menu; a machine row folds its section |
| `m` | The highlighted row's context menu — the machine menu on a machine row, the studio menu on a studio or a workspace's studio |
| `Esc` | Leave the tree, keys back to the terminal |

While Cast owns the keys:

| Keys | Action |
|---|---|
| `↑`/`↓`, `k`/`j` | Walk live roles, studio shells, and the `others` group toggle |
| `←`/`→`, `h`/`l` | Step inline action chips on a role needing attention (prompt, ask, quota/error) |
| `Tab` / `Shift+Tab` | Switch focus to the machines tree |
| `Enter` | Execute highlighted chip, or focus the role/shell terminal |
| `t` / `r` | Jump into targeted Lot inline compose for the selected role |
| `x` / `y` / `d` | Acknowledge an open ask (`x`) or answer a user prompt (`y`/`d`) |
| `p` / `m` / `o` | Peek screen (`p`), open role/studio menu (`m`), or reopen closed role (`o`) |
| `Esc` | Clear active chip first, or return focus to the terminal |

The highlighted row draws the accent `▌` while active (muting to a faint `·` when unfocused). Every
row the launcher's `machines` group names — `Stage log`, `Unfold finished studios (n)`,
`Machine menu` — is the same action this tree's `Enter` and `m` run.

## The studio panel

`Ctrl+B y` — the prefix, then `y` — opens the studio panel (`Studios` level). Pressing the chord
again while it is focused closes it; while it is open but unfocused the chord focuses it. A Herdr
binding on `y` still wins whenever the panel does not own the keys. The chord's tail is
`panel.key` in `~/.config/backlot/config.toml`.

`Alt+L` (`[keys] focus_lot` in `~/.config/backlot/config.toml`) enters the active studio cleanly
across four nested levels (`Studios → InsideStudio(S) → RowActions / Compose`):

- From `Terminal`, `Tree`, `Cast`, or `CallSheet`: opens or expands the Lot if hidden/collapsed and
  enters the target studio on its priority landing row (`user prompt` → `open ask` → `needs you /
  design / card` → `active pane member` → `producer` → `›`), drawn with the heavy accent focus
  border (`┏`/`┃`) and `entered studio` header badge.
- From `Lot(Studios)`: enters the selected studio (or activates `+ new` / `setup`).
- 2nd `Alt+L` inside a studio: jumps directly into `Compose` (`›`).
- Like `Alt+Y`, it falls through under `--plain` and yields to modals and active drafts (`""` unbinds).

While Lot owns the keys:

| Keys | Action |
|---|---|
| `j`/`k`, `↑`/`↓` | Move selection across rows (bounded inside the entered studio; crosses studios at `Studios` level) |
| `PageUp`/`PageDown` | Scroll |
| `Tab` / `Shift+Tab` | Jump to the next / previous non-empty section (`Header` → `People` → `Tasks` → `Exchange` → `›` Input), crossing studios (`InsideStudio` follows the target studio) and wrapping; in `RowActions`: step inline chips (`« chip »`); in empty `Compose`: cycle `producer → cursor role → hollywood` (`Tab` after `/` completes `/verb`) |
| `←`/`→`, `h`/`l` | On a row with inline chips (`[reply r]`, `[ack x]`, `[switch w]`, `[allow y]`, etc.): step into/across `RowActions`; on a studio header at `Studios` level: `→`/`l` enters the studio, `←`/`h` folds |
| `Enter` | Execute highlighted chip, enter selected studio, focus a live person's terminal, toggle a fold, or open a card/task |
| `Space` | Open or close the drawer under a person or task; toggle a `✓ … done` or `□ … closed` fold row; fold/unfold a studio block |
| `t` / `r` / `i` | Targeted inline compose (pre-targets selected role or open ask without inserting `/tell <role> ` text into the input buffer); `/` seeds `/` for commands |
| `x` / `w` | Acknowledge an open ask on selected person (`x`); open Recast dialog for a quota/error role (`w`) |
| `o` | Reopen a closed resumable person |
| `v` | Open the Task & Delivery Sheet |
| `p` | Peek the terminal |
| `y`/`d` | Answer a user-owned prompt |
| `+`/`-` | Raise or lower a task's priority |
| `s`/`f` | Start the stage / finish the studio |
| `m` | The row's context menu — same list a right-click opens |
| `c` | Switch collapsed and expanded |
| `q` | Close the dock |
| `?` | Open this help |
| `Esc` | Unwind one level: `Compose` (resting keeping draft) → `RowActions` → `InsideStudio` → `Studios` (when ≥ 2 studios exist) → `Terminal` (or close in 1-studio / overlay mode) |

Right-click on a dock row selects it and opens the same menu `m` opens on the selection. `Enter` on a studio `✦` / `›` exchange line opens the entry in the Lot Reader.
While an action runs its row spins a dim `⠋ <verb>…` marker on the right edge — a second
press of the same command waits for the first to finish.

[docs/studio/guide.md](studio/guide.md) explains what the panel's marks and blocks mean.

## The Lot Reader

Opening a studio `✦`/`›` report or message (`Enter` on the dock), a Call Sheet headline, talk row or card (`Enter`/`s`), an actor `records` report, or a Task & Delivery Sheet artifact (`Enter`/`o`) opens the **Lot Reader** — an adaptive centered card (leaving the beside Lot Dock undimmed when open from the dock). While reading (`Ctrl+B` prefix chords and `Ctrl+G`/`Alt+Y`/Alt-arrows stay active):

| Keys | Action |
|---|---|
| `j`/`k`, `↓`/`↑` | Scroll 1 line |
| `Space`/`PageDown`/`Ctrl+D`, `b`/`PageUp`/`Ctrl+U` | Page down / page up (`d` stays unbound to avoid prompt muscle memory) |
| `g`/`Home`, `G`/`End` | Jump to top / bottom |
| `←`/`→`, `[`/`]` | Step to previous / next sibling entry, or jump to previous / next `§R<r>.<W\|D\|P\|U>` section inside a `Design` doc (header `◀`/`▶` clicks step too; beside dock `▌` follows live) |
| `t`, `i`, `r` | Open inline composer (`t tell`, or `r reply` targeting `producer` inside an active `Design` doc; `[t] tell` / `[r] reply` under `--plain`), sharing the studio's dock `›` draft and `↑`/`↓` history (`hollywood` uses the Call Sheet draft/history; `Tab` completes `/verb` on studios; `Enter` sends or retries failed sends; `Esc` returns to reading keeping the draft) |
| `o` | Focus the author's live terminal (closing the Reader), or reopen a closed resumable / fixed seat (`□ closed`) |
| `p` | Peek at the author's live screen read-only (never carrying a prompt; omitted when closed) |
| `v` | Open the Task & Delivery Sheet for the entry's studio/task (closing the Reader) |
| `y` | Copy the unwrapped raw UTF-8 source text via OSC 52 (never answers permission prompts) |
| `a` / `x` | Apply / cancel an open actionable card, or press `a` on a waiting `Design` doc (`WaitingUser` / `SuggestSkip`) to open sign-off confirmation (inert on finalized `-final.md` / read-only views) |
| `?` | Open key help (`Ctrl+B ?` also works in reading mode) |
| `Enter` | Close read-only views (no-op on actionable cards) |
| `Esc`, `q` | Close inline compose keeping draft (first `Esc`), then close the Reader keeping any draft visible on the dock |

## The opening page

With no studio (no `backlot` document yet, or a good one with zero studios) an opening page
covers the pane area and owns these keys. The client waits for its first `backlot` read before
drawing the page — at most two seconds — so a client that already has studios never flashes it:

| Keys | Action |
|---|---|
| `n` | New studio — the native four-step dialog (machine & repo, id & title, cast, check & start) |
| `h` | Tell Hollywood — the input line, only when `[hollywood]` is configured |
| `s` | Start the stage, only when it is not running |
| `q` | Detach |
| `Esc` | Hide the page for this session; `new_workspace` brings it back |

`new_workspace` shows the page instead of an empty workspace — in studio mode every new terminal
belongs to a studio, so the empty-workspace flow does not apply. With at least one studio it
never covers the studios: it opens the new-studio dialog directly instead.

## The Hollywood bar

The key is `Alt+Y` (`call_sheet`) / `Ctrl+B i` (`prefix_call_sheet`); the lot header advertises `alt+l`,
`alt+y`, and the active focus breadcrumb. `Alt+Y` — a direct key, no prefix — switches cleanly from
any non-modal region (`Terminal`, `Tree`, `Cast`, `Lot`): from Hidden or Collapsed it expands and
lands directly on the first blocking wait (`Resting`) whenever blocking items wait (`!B > 0`), or
straight into Compose (`›`) inside `HOLLYWOOD` when `blocking == 0` and `[hollywood]` is configured
(unconfigured keeps wait/frame landing). From Expanded, one `Alt+Y` collapses back keeping any
draft. Toast jumps (`Ctrl+B o` or click) still land on their named item in Resting. Collapsed, the bar is the **lot pill** in the chrome row: a reserved, clickable segment at the right end of
the tab bar — or of the one-row studio header on a studio workspace — that counts the urgent
items (`U`: your prompts, stopped stages, ledger errors), the open cards and studios ready to
finish (`C`), and the studios (`✦`). In studio mode the bar exists even with no `[hollywood]`
table, in its no-agent form; `backlot --plain` has no bar at all, and `Alt+Y` there reaches the
program. `[keys] call_sheet` rebinds the direct key (empty string unbinds it), `[keys]
prefix_call_sheet` the prefix-chord tail (`Ctrl+B i` by default), and `[hollywood] key` fills
whichever slot `[keys]` leaves unset. `[hollywood] start` picks the start policy: `collapsed`
(the default — the bar no longer opens by itself), `when_waiting` (expanded only while U > 0),
or `expanded`. While the band is expanded it owns these keys (`Alt+arrows` still step studio and
role navigation cleanly from Compose):

| Keys | Action |
|---|---|
| `Tab`/`Shift+Tab` | Cycle the 3-zone ring in screen order (`WAITING` → `HOLLYWOOD` compose → `STUDIOS`), skipping empty zones; `Shift+Tab` reverses |
| `←`/`→`, `h`/`l` | In `STUDIOS`: move across the leading `[✦ hollywood]`, studio chips/frames and `[+ new]`; in Compose with an empty draft: step the same compose target, skipping `[+ new]` (with text, they move the cursor); in `WAITING` / `HOLLYWOOD`: move the highlighted action chip across the selected item |
| `↓`/`↑`, `j`/`k` | In Compose: plain `↑`/`↓` recall prior `user` messages to Hollywood (consecutive repeats collapsed, live draft saved/restored past newest). In Resting: step across visible rows (`WAITING ↔ HOLLYWOOD ↔ STUDIOS`) with zone expansion following focus |
| `1`–`9`, `0` | Jump to a frame (`1` is `[✦ hollywood]`), `0` to the new-studio frame; `Home` reaches `[✦ hollywood]` |
| `Enter` | In Compose: send `tell hollywood` — with `--about <studio>` when a studio is the target — and stay ready on `›` (empty rests). On a waiting row: run the highlighted action chip (`allow y` by default on a prompt, `show ↵` on a card, `open ↵` focuses the role terminal); on a studio frame, headline or talk row: open or read it |
| `y` / `d` | On a prompt row: `backlot approve … allow` / `deny` on the prompt's machine — only when the runner can answer (a runner with no approval key shows `answer in its terminal` and these keys do nothing there) |
| `p` | On a prompt row: peek at the role's live screen, read-only |
| `s` | On a stage row or a stopped-stage frame: `backlot stage start` on that machine |
| `a` / `x` / `s` | On a card row: `backlot card apply` / `cancel` / `show` |
| `f` | On a ready row: arm `finish studio?`, then `y` runs `backlot studio finish`, `n`/`Esc` stands down |
| `n` | New studio — the dialog, with the bar collapsed first |
| `i` | Edit the `tell hollywood` line, with an agent |
| `w` | Switch Hollywood's agent — opens the unified switch/setup picker prefilled from `[hollywood]` (and prefers an alternative runner when out of quota or blocked) |
| `m` | The selected row's context menu (`Switch agent…` on the title row opens the unified picker) |
| `?` | The key list, in `Ctrl+B ?` |
| `PageUp`/`PageDown` | Scroll the waiting list |
| `Esc` | In Compose: rest on `›` keeping any draft (even when empty). In Resting: collapse to the pill |


The STUDIOS strip starts with `[✦ hollywood]`; the expanded frames layout starts with a small
`✦ hollywood` / `general` frame. The selected strip item is the compose target, with `✦ hollywood`
the default for general requests. Selecting `[+ new]` never changes the target. The compose chip
shortens `hollywood · memory-next` through `✦ · memory-next` and `memory-next` to `✦`; the placeholder
reads `tell hollywood about memory-next…` for a studio target. A reply (`↩ studio · role`) still
overrides the chip until `Esc` returns to the target. The target persists for the client run, but a
studio that disappears resets it to `✦ hollywood`.

A click on a row selects it and acts like `Enter`; a click on a chip runs that chip's action.
A right-click on the title or a row opens the context menu; a click on the input line opens it
for editing, and the wheel scrolls the frames sideways or the waiting rows under the pointer.
A click outside the expanded bar collapses it to the pill and hands the keys to what is under
it. The `+ new studio` frame is the exception: it is a button, and a click opens the
new-studio dialog directly.

The setup line — or `w` anywhere in the resting Call Sheet, `[switch w]` on a blocked/quota
Hollywood row, `Switch agent…` from the title/lot menu, the dock's `⏎ hollywood setup` row, or
the settings overseer row — opens the unified **Hollywood switch/setup picker**: a runner picked
from `backlot runners --json` (installed only), that runner's model catalog with `auto` first
(`e` types a free model name), and its effort list where the runner has one. `↑`/`↓`/`Tab` move
between the rows, `←`/`→` cycle a value, `Enter` opens the model list or applies, `Esc` or a
click outside closes it. While Hollywood is live on a running stage, applying runs
`backlot hollywood switch --no-wait` for a **make-before-break handoff** (`p` peeks the
candidate during verification, `x` cancels before commit, `y`/`d` answers a candidate prompt);
before initial setup or when the stage is offline, it runs `backlot hollywood setup`.

## Studio menus and dialogs

`m` on a dock row, `m` on a Call Sheet row, right-click on either (or on a cast row or the
studio header), and `Ctrl+B m` from a focused pane all open the same context menu for that
target: focus/peek/sheet navigation, prompt answers, task verbs, tells and the lifecycle
commands. `↑`/`↓` and `Enter` walk it, each item's shown letter activates it, and `Esc` or a
click outside closes it. An item that would be a no-op is dimmed with its reason (`current`,
`no terminal`, `unreachable`) or hidden entirely.

The menu's `…` items open the native dialogs — a reason field (pause, resume, abandon,
takeover; card cancel and finish take an optional one), a confirm card (close a role, stop the
stage, clear stale attention, answer a director-routed prompt), the four-row Tell editor, and
the Revise editor prefilled from `requirements/v<n>.md` (`Ctrl+E` rewrites it in `$EDITOR` on a
local studio). Every dialog cancels on `Esc` or a click outside and submits with `Enter`/`y`.

Every `backlot` command the TUI runs answers the same way: the row spins `⠋ <verb>…` while it
runs, a success toast shows for 3.5 seconds, and a failure card holds for 8 seconds with the
command's first `stderr` line — a remote studio's toast always names its machine (`host-b:
paused task t1` / `host-b failed: …`). `C` on the failure card, or a click on `copy cmd`,
writes the exact command line (`ssh <machine> -- backlot …` for a remote studio) to the
clipboard; `Esc` or a click dismisses it. A mutation that lands while its machine's stage is
stopped keeps the success title but says `recorded on disk · stage stopped` and holds the full
8 seconds with a `[s] start stage` chip — `s` or a click runs `backlot stage start` on that
machine and dismisses it.

## The New Studio dialog

Every studio-mode new-studio entry — `Ctrl+B N` over a studio, `n` on the opening page or in the
Call Sheet, the `+ new studio` frame, the sidebar's `new · <machine>` (which preselects that
machine) — opens the same four-step overlay: **1 Machine & Repo**, **2 ID & Title**, **3 Cast**,
**4 Check & Start**. `Esc` steps back (4→3→2→1, then closes with the values kept), `Ctrl+C`
cancels from any step, and a click outside closes it. Step 1's `Ctrl+R` re-checks the machines'
reachability and `backlot --version`.

| Step | Keys |
|---|---|
| 1 Machine & Repo | `Tab` between the machine list and the repository list; `↑`/`↓` move; `→`/`←` descend/ascend a directory; a printable key filters live; `Enter` picks the repository. A machine without `backlot`, or offline, shows its reason and cannot be picked; a repository another studio uses warns. Git repositories lead, workspaces follow, plain `will git init` directories come last; dot-directories stay hidden until the filter starts with `.`. |
| 2 ID & Title | `Tab`/`↑`/`↓` between fields; the id validates live against `[a-z0-9][a-z0-9_-]*` and that machine's existing studios; `Enter` continues. The **Kind** field is a five-value choice — `space` opens its list, `←`/`→` (or `h`/`l`) cycle it, and a click opens it too; it starts at `let the producer propose` every time and is not remembered. |
| 3 Cast | `↑`/`↓` pick the role, `Tab` moves across the runner/model/effort cells, `←`/`→` (or `h`/`l`) cycle the focused cell. `Space` opens the runner list on RUNNER — seating a runner with `Enter` chains into that runner's model list — opens the model list on MODEL, and takes the next value on EFFORT; a click on RUNNER opens the runner list too. Choosing a model seats it and moves to EFFORT when the runner has efforts; `Esc` in the chained model list keeps the new runner's default model. `Enter` runs the step-4 dry run from every column outside a list, and inside an open list it seats the pick first. `a` adds an actor candidate, `x` removes one; `e` on a model cell types a free-text model; `Ctrl+E` edits the generated cast.toml in `$EDITOR` and reloads it; `Ctrl+R` re-probes. |
| 4 Check & Start | `Space` toggles `[x] Ensure stage is running`; `Enter` runs `backlot studio new` on the target machine — over hc's `terminal.run` when it is remote — then `stage start` when checked, and the new producer's terminal takes focus. At `80×24` the checkbox label is truncated clear of the `Create ⏎` button. |

The dialog creates a studio on any attached machine: every question is answered by running
`backlot … --json` on that machine, so a remote repository path is never checked against the
local disk. A remote studio's cast travels on stdin (`studio new --cast -`) — no file is left
behind. In a terminal, `backlot studio new --interactive` still asks the same questions.

## Studio keys

backlot is always in studio mode (start it with `--plain` for the plain multiplexer), so five
direct keys — no prefix — move between studios and roles or jump straight to the lot. They are
bound in `~/.config/backlot/config.toml` and default to `Alt+PageUp/PageDown`, `Alt+arrow` and
`Alt+L`. Studios are a vertical list in both the machines tree and the lot, so the studio step
lives on the page keys; `Alt+Left`/`Alt+Right` stay free for the terminal:

```toml
[keys]
previous_studio = "alt+pageup"
next_studio = "alt+pagedown"
previous_role = "alt+up"
next_role = "alt+down"
focus_lot = "alt+l"
focus_tree = "prefix+t"         # default Ctrl+B t
focus_cast = "prefix+a"         # default Ctrl+B a
```

| Keys | Action |
|---|---|
| `Alt+PageUp`, `Alt+PageDown` | Previous or next studio in document order (respecting `studio-follow`). Switches the main pane to that studio's remembered member and **preserves** focus in `Lot`, `Tree`, or `Cast` when one of those regions holds keyboard focus. |
| `Alt+Up`, `Alt+Down` | Inside a studio workspace: previous or next member of the current studio in cast order, then its shells (updating `Cast` selection too when focused there). Wraps around and skips people with no live terminal. |
| `Alt+L` | Direct entry into the Lot on the active studio's priority row (`InsideStudio`, or 2nd press into `Compose`); enters the selected studio from `Lot(Studios)`, and switches cleanly from `Tree`, `Cast`, or `CallSheet`. |

Focusing goes through the panel's existing focus path (workspace, tab, pane): it only moves the
focus — no pane and no program is resized — and a focused dock, the Call Sheet or a card that was
up releases the keys to the pane the switch lands on.

These keys exist only in studio mode — that is, always unless you run `backlot --plain`. They
win over a Herdr binding on the same key — the usual Herdr config binds `previous_agent = "alt+up"`
and `next_agent = "alt+down"` — so set different chords in either file if you want both;
`Ctrl+B ?` lists each studio key near the top of its studio group with the Herdr action it shadows
on your config, and Enter on one runs the navigation. `Alt+Left`/`Alt+Right` are not claimed by
backlot, so the program gets them. Outside a studio workspace,
`Alt+PageUp`/`Alt+PageDown` enter the current studio; `Alt+Up`/`Alt+Down` own the key
only inside a studio workspace — on your own workspaces and on the `backlot` stage workspace the
role keys fall through to Herdr's `previous_agent`/`next_agent`. With no studio at all, all four
keys are Herdr's again. Under `--plain` Herdr's
bindings, or the program, get the keys exactly as before. An empty string unbinds a key; a value
that does not parse falls back to the default with one notice naming the file.

They also work while the studio panel has the focus. While a float is shown, the float takes
every key except its popup chord — hide the float first to switch studios or roles, as for the tab
and agent keys below. While the keyboard is locked (`Ctrl+G`) the program gets them instead, and in
copy mode they do what Herdr's `previous_tab` does there.

## Scrolling a pane

`PageUp` and `PageDown` page the focused pane's scrollback by one pane height when the program does
not use them itself: a shell or a line editor on the normal screen, like a prompt that takes pasted
text. A program on the alternate screen, one reporting the mouse, or a pager in application cursor
mode gets the keys instead, so `less`, `vim` and similar apps keep their own paging. Modified page
keys such as `Ctrl+PageUp` always reach the program, and any key the program does get jumps the view
back to the bottom. The mouse wheel scrolls the pane the same way.

Inside a persistent floating terminal (`type = "popup"`, `persistent = true`), the same rule pages the
float's own scrollback, the mouse wheel scrolls it when the program does not report mouse input, and the
pane behind it never moves. A mouse-reporting program still receives the wheel, like a pane.

## Copy mode

`Ctrl+B [` enters copy mode on the focused pane. The program gets none of these keys; the copy cursor
walks the visible screen and the scrollback above it, and `y` copies the selection through OSC 52.

| Keys | Action |
|---|---|
| `h` `j` `k` `l` or arrows | Move the copy cursor |
| `w` `b` `e` | Next word start, previous word start, word end |
| `W` `B` `E` | Same, on whitespace-delimited big words |
| `{` `}` | Previous or next paragraph (blank line) |
| `0` `Home` | Line start |
| `^` `$` `End` | First non-blank cell, line end |
| `g` `G` | Top of history, bottom of the screen |
| `Ctrl+U` `Ctrl+D` | Half page up, half page down |
| `PageUp` `PageDown` | Full page up, full page down |
| `/`, `?` | Search forward or backward; `Enter` runs it, `Esc` cancels |
| `n` `N` | Repeat the search forward or backward |
| `v` or `Space` | Start a selection; `V` selects whole lines |
| `y` or `Enter` | Copy the selection and leave copy mode |
| `Esc` | Clear the selection or search; press again to leave |
| `q` | Leave copy mode |

Rebind the entry key with `keys.copy_mode` in your Herdr config, for example `copy_mode = "prefix+escape"`.

The prefix still arms inside copy mode (unless a search prompt is open): press it, then a normal
binding key, or `Esc` to cancel the armed prefix. Because the prefix key is claimed first, the
copy-mode `Ctrl+B`/`Ctrl+F` page keys only fire when you have bound a different prefix.

Entering copy mode drops any mouse selection in progress.

## Mouse selection

Drag in a pane to select; releasing copies the selection through OSC 52. Rows the terminal wrapped
come back as one line. Rows a program wrapped itself (agy and many TUIs break long lines at a space
and indent the continuation) keep their line breaks.

Hold `Alt` while you drag to copy the selection as one line, ready to paste as a command: each row is
trimmed, blank rows drop, and rows join with one space (none between two CJK characters). In a pane
that captures the mouse, `Shift`+drag or `Alt`+drag still selects locally. `Alt` joins the rows there
too, so use copy mode for a multi-line copy from such a pane when your terminal keeps `Shift`+drag
for itself.

Inside a popup terminal there is no copy mode: drag with the mouse to select over the popup's visible
frame and the selection copies on release, through the same OSC 52 path as pane selection.

## Alt shortcuts

None of these are bound by default. Add the ones you want to `~/.config/herdr/config.toml`, then press `Ctrl+B Shift+R`
to reload it.

### Update

`prefix+u` opens the update card when a newer backlot is known, or the release notes of the running version right after
an upgrade. Rebind it with `keys.update` in your Herdr config, for example `update = "prefix+x"`; a binding you set wins
over the default.

### Switch agents

```toml
[keys]
previous_agent = "alt+up"
next_agent = "alt+down"
```

| Keys | Action |
|---|---|
| `Alt+Up`, `Alt+Down` | Previous or next entry in the sidebar's agents list. Wraps around. |

Tab switching has no key in backlot: `previous_tab`/`next_tab` in this file are ignored.

`Alt+Up` and `Alt+Down` follow the agents list, so one press can land in another pane, tab, workspace or machine.
Machines that are offline are skipped. Plain shells aren't in the list: a program counts as an agent only while it has
a status.

### Which terminal was focused

A `[[keys.command]]` popup, pane or shell command, and a persistent float, learns which terminal had focus when you
pressed the key. hc-tui sets these environment variables:

| Variable | Local terminal `t7` | Terminal `t3` on machine `host-a` |
| --- | --- | --- |
| `HC_FOCUSED_TERMINAL` | `t7` | `t3` |
| `HC_FOCUSED_MACHINE` | empty | `host-a` |
| `HC_FOCUSED_SPACE` | space name | space name |
| `HC_FOCUSED_TAB` | tab name | tab name |

The terminal id is the one valid on its own machine, so `hc` calls on that machine accept it as is. `HC_FOCUSED_SPACE`
and `HC_FOCUSED_TAB` are set only when the terminal has them. With nothing focused none of the four exist. The command's
own `HC_TERMINAL_ID` and `HC_TERMINAL_SOCKET` are not changed.

How the command runs: a `popup` or `pane` command is run as a shell line by the machine of the focused terminal. A
remote popup starts in that machine's home directory, a `pane` in the space's folder. A `shell` command is sent to that
machine as a shell line. The variables are added to it, as `export NAME='value'; ` in front, only when the command
mentions `HC_FOCUSED_`, and that needs a POSIX shell (sh, bash, zsh) on the target machine; a `shell` command that
doesn't mention them runs unchanged. A persistent float gets the values from the moment it was first started, not from
later key presses.

#### `machine = "local"`: run on the connected core's machine

hc-tui only: a `shell` or non-persistent `popup` command runs on the machine of the focused terminal. Set
`machine = "local"` (default `"focused"`) to run it on the machine running the connected core even when the focused
pane is on another machine. When using `hc-tui --remote`, this is the SSH/core host, not the computer running the
hc-tui client. `HC_FOCUSED_TERMINAL` and `HC_FOCUSED_MACHINE` are unchanged, so the command still knows which remote
terminal was focused. `machine = "local"` on a `pane`, `plugin_action` or persistent popup command is ignored with
a diagnostic, as is any value other than `"focused"` or `"local"`. Explicit `machine = "focused"` is the default
and is accepted silently.

### Floating terminal

A `[[keys.command]]` entry binds a key to a command. With `type = "popup"`, the command runs in a floating terminal over
the current tab. This one opens your shell on `Alt+F`:

```toml
[[keys.command]]
key = "alt+f"
type = "popup"
command = "exec \"${SHELL:-sh}\""
description = "open floating terminal"
width = "80%"
height = "80%"
```

![A floating shell opened with Alt+F](images/alt-f.gif)

`width` and `height` take a percentage or a number of cells. While the popup is open, every key goes to it, including
`Esc`.

A popup that just runs an interactive shell — like the `Alt+F` example above — is a *persistent float* per tab: press the
key again to hide it, press it once more to bring it back. Leaving the tab hides it too, but the program keeps running
and coming back shows it again if it was open when you left. It starts in the project directory of the tab it belongs
to, and it ends only when its program exits or when you close that tab or workspace. Other popup commands stay
one-shot: they close and end when you leave the tab. Set `persistent = true` on a `[[keys.command]]` entry to give any
popup command the same per-tab behavior, or `persistent = false` to keep even a shell one-shot. While a float is
starting, its own chord is held back until the terminal is up.

While a float is shown, it takes every key except the `[[keys.command]]` popup chords: those still run their
command, so `Alt+F` hides the float instead of typing into it. Everything else reaches the program, including the
`Alt+arrow` tab and agent shortcuts, `Ctrl+G` and `Esc`; hide the float first to switch tabs or lock the keyboard.
A locked keyboard sends its keys to the shown float, not to the pane behind it, and the popup chord still hides the
float. Plain `PageUp` and `PageDown` page the float's scrollback as described under
[Scrolling a pane](#scrolling-a-pane).

Dragging in a persistent float selects absolute scrollback rows just like a pane: the highlight stays on
the same text while output or scrolling moves the viewport, dragging beyond the top or bottom edge
auto-scrolls, and release copies the originally selected text. One-shot popups keep their visible-frame
selection.

For a persistent float, `width` and `height` percentages are shares of the whole terminal window, so the
centered float may cover the sidebar and tab chrome. Explicit cell counts still size the frame exactly.
One-shot popups continue to resolve percentages against the pane surface.

Both persistent floats and one-shot popups draw a unified modal frame: the background dims, a 1-cell outer gutter and rounded `╭╮╰╯` border lift the popup onto an elevated surface, and a 1-cell drop shadow sits right and below (Herdr themes still keep terminal-default cells translucent inside the VT area). Persistent floats add a rich title carrying the binding, owning tab, and program, with the hide chord hinted on the right — the hint drops when the frame is too narrow to show it clear of the title. The border is the theme accent while focused and turns muted while the keyboard is locked (`Ctrl+G`). You can toggle backdrop dimming and shadows in `~/.config/herdr/config.toml` via `[ui] popup_backdrop` (`"dim"` or `"none"`) and `popup_shadow` (`true` or `false`).

```text
╭ float alt+f — work — zsh          alt+f hide · esc sends to program ╮
│                                                                   │
│  ~/project                                                        │
│  $                                                                │
│                                                                   │
╰───────────────────────────────────────────────────────────────────╯
 ░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░
```

## Pasting text and images

`Ctrl+Shift+V` pastes text. That is your terminal's own shortcut, and the program receives it as a bracketed paste,
unchanged. While a popup is open the paste goes to the popup's program, wrapped only when that program asked for
bracketed paste, just like a pane.

On a remote endpoint `Ctrl+V` pastes a clipboard image instead. backlot reads your local clipboard, uploads the image
to the program's machine with `terminal.put`, and the program receives the path of the uploaded file. This applies to
`backlot --remote`, to backlot running inside an SSH session, and to a focused terminal on another machine
(`machine/tN`). On a plain local endpoint `Ctrl+V` goes to the program unchanged. Local programs read the clipboard
themselves, and Vim needs it for block-visual.

The trigger is `keys.remote_image_paste` in `~/.config/herdr/config.toml`, default `"ctrl+v"`. Set it to `""` to
disable the key. Two other gestures do the same thing wherever it applies: dropping an image file on the window, and
an empty bracketed paste. An empty paste is what a terminal sends for `Ctrl+Shift+V` when the clipboard holds only an
image. PNG, JPEG, GIF, WebP and BMP are recognized, up to the 8 MB `terminal.put` limit. On Linux the read needs
`wl-paste` under Wayland or `xclip` under X11.

A copied image file works too. A file manager puts `x-special/gnome-copied-files` or `text/uri-list` on the
clipboard, and some tools put one absolute image path in `text/plain`. backlot resolves the local file and uploads its
bytes, the same way as a drop.

A paste that cannot work never fails silently. When the clipboard holds no image and no readable image file, `Ctrl+V`
still reaches the program, and a notice says so. When nothing can read the clipboard at all (no display, no tool, or a
clipboard owner that stopped answering), the notice says why.

## Studio-at-rest main pane

When a committed studio switch selects a studio with no live terminal, the main pane shows that studio's studio-at-rest card rather than the previous studio's terminal. The card uses the bare studio header, lists the cast and next step, and isolates keyboard, paste and pane mouse input from the hidden attach. Enter wakes a resumable parked producer once; passing a parked studio with Alt+PgUp/PgDn does not wake it. The view clears as soon as any terminal is focused, including a producer seated through the pending-focus path. The MACHINES tree marks the studio's execution machine — a `--machine` worker when recorded, otherwise the ledger machine — even while the studio is parked or has no live terminal.
