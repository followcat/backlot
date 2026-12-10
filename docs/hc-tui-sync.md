# Syncing with upstream `hc-tui`

backlot is a downstream fork of [hc-tui](https://github.com/followcat/hc-tui) (`https://github.com/followcat/hc-tui.git`). Each upstream release is selectively integrated via a two-parent Git merge so Git history records what was examined while backlot keeps its own product identity, studio surfaces, and existing tests.

> **PR landing rule — Merge commit only:** Always land an `hc-tui` sync branch onto the target branch with a **merge commit** (never "Squash and merge" or "Rebase and merge"). Squashing or rebasing discards the second parent (`^2`) pointing to the upstream `hc-tui` commit, which breaks `git merge-base --is-ancestor` and leaves Git without an updated merge base so future `git merge` runs replay and re-conflict already-triaged commits.

## Standing policy: `backlot` wins

Whenever an upstream `hc-tui` commit overlaps with, narrows, or conflicts with an existing `backlot` feature, studio UI surface, keybinding, or test, **`backlot` keeps its own behavior and tests** unless a change explicitly decides otherwise:

- Never remove or weaken pre-existing `backlot` tests or features to accommodate upstream diffs.
- Re-use `backlot`'s existing implementation when both repos solved the same problem independently; port at most surgical bug fixes (for example, the `1003` any-event hover suppression in `f447ddbc`).
- Document every intentionally excluded upstream feature and its protected `backlot` counterpart in the standing table below so future syncs do not re-introduce it by accident.

## Merge runbook

1. **Ensure the upstream remote is present** (`upstream` by default, or `hc-tui` locally):
   - Run `sh tools/hc-tui-behind.sh` (or `HC_TUI_REMOTE=hc-tui sh tools/hc-tui-behind.sh` if using the `hc-tui` remote; pass `--no-fetch` for offline checks against already-fetched refs).
2. **Review upstream changes since `hc-tui base`:**
   - Read the `hc-tui base` commit recorded in [compatibility](compatibility.md) and inspect `git log --no-merges --oneline <base>..<target>` (typically `<remote>/main` or the target release tag).
   - Triage every upstream commit/PR into **Taken**, **Left out** (including unsure/test-pinned UX divergences), or **Kept backlot implementation**.
3. **Create a two-parent merge commit:**
   - Run `git merge --no-ff --no-commit <target>` from the integration branch. Never cherry-pick without recording `<target>` as the second parent (`^2`).
   - Resolve conflicts following the standing backlot-wins policy and the exclusion table below.
   - Preserve key reconciliations when merging nearby areas:
     - Keep backlot's brand, version, `backlot` binary name, `README.md`, `AGENTS.md`, `docs/{install,plan,requirements}.md`, `.github/pages/*`, and `.github/workflows/{pages,release,nightly-smoke}.yml`. In `docs/{parity,sidebar}.md`, retain backlot's own sections and merge only doc hunks matching taken upstream features.
     - Preserve `.github/workflows/ci.yml` macOS / `macos-repeat` `actions/cache@v4` `id: zig-cache` step headers (restored in `6e4f7136`) alongside backlot's workspace-wide checks/tests (including `real_stage`, `real_two_studios`, and `real_hollywood` in `integration`, preserved in `438302ca`).
     - In `crates/hc-tui/src/app/mod_tests/branch_probe.rs` (`publish`, reconciled in `7844bd68`), preserve `app.set_server_pointer(Some("host-a".into()), None)`, and keep `self.tick_branch(now);` wired in `crates/hc-tui/src/app/wake.rs` (covered by `housekeeping_deadline_reprobes_branch_and_advances_due`, restored in `f20acc89`).
     - Keep all fixtures, tests, and docs strictly neutral (`host-a`, `alice`, `/home/user`).
   - Commit the merge (retaining both parents, matching the `v0.1.29` sync merge `438302ca` with `^1 = 1bf6297e`, `^2 = 36edcf15`), plus focused follow-up fix/doc commits on top as needed.
4. **Update sync metadata:**
   - Update ``hc-tui base: v<tag> (`<40-char-sha>`)`` (keeping the exact format expected by `tools/hc-tui-behind.sh`) and any changed capability rows in [compatibility](compatibility.md).
   - Add user-visible arrived changes under `## Unreleased` in [CHANGELOG.md](../CHANGELOG.md). **Do not** list upstream items that were left out.
   - Update the standing tables below if new exclusions or reconciliations were established.
5. **Verify before pushing / opening a PR:**
   - `sh -n tools/hc-tui-behind.sh`
   - `sh tools/hc-tui-behind.sh --no-fetch` (or without `--no-fetch` with network) reports `0` commits and `0` releases behind when synced to upstream `main`.
   - `git merge-base --is-ancestor <target> HEAD` exits `0`.
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test -p hc-tui --example parity_cells && python3 -m unittest discover -s scripts/parity -p test_*.py`
   - `sh scripts/check-test-tmp.sh` (or `cargo test`)

## Standing exclusion list (left out on `backlot`)

These upstream `hc-tui` items are excluded by default on future merges until explicitly reconsidered. Preserving them keeps `backlot`'s UX and tests intact:

| Upstream item | Status | Protected `backlot` behavior & tests |
|---|---|---|
| Release bumps `v0.1.21`–`v0.1.32` (`e5a9d3aa`, `0f107e4f`, `57d37fcb`, `c7627a09`, `2ec075fd`, `0bca7dda`, `5940e4a1`, `4a2d65fb`, `2c47a8f4`, `v0.1.30` `#118` `86cbaf34`, `v0.1.31` `#120` `6a872c45`, `v0.1.32` `#127` `f288e766`), `#85` (`0ecb7255`), `#86` (`708ab6f7`), `#73` (`ad4b4dec`: `CONTRIBUTING.md`, `.github/pull_request_template.md`), `#109` (`d3711d8e`), `#110` (`36edcf15`), `#122` (`5f466cfb`: `README.md`, `.github/pages/index.html`), `26e4f168` (`pages.yml`), upstream `docs/images/*`, `.github/pages/sitemap.xml` | Left out | `backlot` version (`0.6.48`+), `backlot` binary, `README.md`, `AGENTS.md`, `CHANGELOG.md`, `docs/{install,plan,requirements}.md` (plus backlot sections in `docs/{parity,sidebar}.md`, which merge only hunks matching taken upstream features), `.github/pages/*`, `.github/workflows/{pages,release,nightly-smoke}.yml`. |
| `#97` (`d0d4b630`): `GlobalMenu` on sidebar `menu` launcher | Left out | Preserves `backlot`'s `Ctrl+B ?` keybind launcher (`crates/hc-tui/src/app/mod_tests/studio_mouse.rs::the_menu_button_opens_the_keybind_launcher`) and `--plain` dead hit (`the_menu_button_stays_dead_in_plain`). `global_menu*` omitted. |
| `#84` (`123ae632`): `New workspace` / drop `Connect` on `ContextMenuTarget::Machine` | Left out *(unsure / test-pinned)* | Preserves studio `StudioMenu` (`machine_menu`) and pinned test `crates/hc-tui/src/chrome/menu_tests.rs::machine_items_are_the_hc_tui_extension` (`["Add machine"]` / `["Connect", "Rename machine", "Remove machine"]`). |
| `#79` (`a02e2d11`) + `#88` (`8ad73e58`): `nest_worker_terminals` + `WorkerPopup` | Left out *(unsure / scope & UX)* | Preserves flat workspace tab projection, `CastView` studio panel, `#360` `studio_peek`, and `U6c` `install_machine` (`PopupPending.install_machine`, `PopupState.install_machine`). |
| `#103` (`f29ccf92`): disconnected-machine top banner & empty-pane placeholder | Left out *(unsure / scope & UX)* | Preserves Call Sheet strip, `toast_surface` (`card_top_offset` in `crates/hc-tui/src/app/notices.rs`), server-managed opening screen, and `#412` `draw_studio_rest` pinned by `crates/hc-tui/src/app/mod_tests/studio_machines.rs::a_parked_hub_machine_studio_marks_its_worker_not_local`. |
| `#106` (`44eb3912`): `Mods::SHIFT`-only local-selection narrowing | Left out (narrowing only) | Preserves Shift or Alt (`Mods::SHIFT` / `Mods::ALT`) local selection (`crates/hc-tui/src/app/pane_mouse.rs`, `v0.6.26` `6f350ab6`) and `Alt+drag` single-line join copy (`#423` `cb3b3587`), tested by `crates/hc-tui/src/app/mod_tests/mouse_selection.rs::{shift_drag_selects_inside_a_mouse_tracking_pane,alt_drag_selects_inside_a_mouse_tracking_pane}`. |
| 5-phase opt-in sidebar redesign: `#111` (`e590e6e7`: `fold_worker_helpers`, `fold_idle_agents`), `#112` (`98a77f78`: `pinned_agents`), `#113` (`8163561a`: `compact_sidebar`, `sidebar_search_bar`), `#115` (`9980fb37`: `space_identity_marks`), `#117` (`b12fca03`: `sidebar_collapsed_mode = "rail"`), and follow-up `#119` (`f04cb2c8`: outermost folded ancestor on worker-helper toggle) | Left out *(sidebar divergence)* | Spans `94` files (`+13,142/-689`) across `36edcf15..b12fca03` (`96` files, `+13,147/-692` across `36edcf15..86cbaf34` incl. `#118`) with no standalone bug fixes or non-sidebar capabilities; Round 3 follow-up `#119` (`f04cb2c8`, `8` files, `+754/-51`) depends on the worker/idle folding introduced in `#111`–`#112`, stacked with `#113`/`#115`/`#117` in the excluded redesign: its changes to `crates/hc-tui/src/chrome/agent_reveal.rs` and `toggle_focused_agent_helpers` in `crates/hc-tui/src/app/agent_folds.rs` trace directly to `#111`–`#112`, and its worker/idle fold tests in `crates/hc-tui/src/chrome/endpoint_agents_tests.rs` (while `crates/hc-tui/src/app/agent_folds.rs` and `crates/hc-tui/src/chrome/endpoint_agents_tests.rs` exist on `backlot` only for Round 1 `#78` space-header folding, those `#119` items and `chrome/agent_reveal.rs` are absent and `#78` space-header folding is unaffected). Vertical stack `#111` -> `#112` -> `#113` -> `#115` -> `#117` modifies 6 upstream files absent from `backlot` (`5e26961f`): `crates/hc-tui/src/app/worker_popup_mouse.rs`, `crates/hc-tui/src/chrome/{agent_nesting,agent_connector_tests,agent_tree_fixture}.rs` (`#79`/`#88`), and `crates/hc-tui/src/{app,chrome}/global_menu.rs` (`#97`). Sub-features are coupled at `b12fca03`: `chrome/agent_idle_folds.rs` uses `chrome/agent_helper_folds.rs` (`FoldInput`, `FoldedEntry`, `emit_group`), `#112` `chrome/agent_pins.rs` calls `agent_nesting::depths_by_group` and `agent_panel_nests_workers`, and `#112` edits `crates/hc-tui/src/chrome/{menu,menu_tests}.rs` (pinned by excluded `#84`). `crates/hc-tui/src/{chrome,app}` (incl. `studio_tree.rs`, `studio_rows.rs`, `modebar.rs`, `lot*.rs`) and `CastView` (`crates/hc-tui/src/cast/mod.rs`) diverged from `36edcf15` by `372` files (`+74,147/-6,971`), and the 7 shared sidebar files touched by `#111`–`#117` (`chrome/{agent_folds,agent_rows,agents,endpoint_agents,menu,render,sidebar_render}.rs`) differ by `+610/-401`. Round 4 upstream `#126` (`06d4c78c`: hydrate compact/rail status age from `status_ms`) stays excluded: its target files `crates/hc-tui/src/app/agent_status_clock.rs`, `crates/hc-tui/src/project_worker_rows.rs`, and `crates/hc-tui/src/chrome/agent_urgency.rs` are absent on `backlot`, while `hc-proto`'s incremental `status_ms` handling is taken via `#121` (`c157a13c`). Any future folding, pinning, compact, or rail sidebar capabilities will be designed separately on `backlot`'s own sidebar architecture. |

## Upstream items superseded by `backlot` implementations

| Upstream item | Retained `backlot` implementation & notes |
|---|---|
| `#75` (`c48f4050`): persistent float size | Kept `backlot` `#183` (`90b6d752`) persistent float size after restart. |
| `#80` (`3929f171`): floating popup visual polish | Kept `backlot` `#177` (`831b10f6`) + Babylon themes (`#230`–`#235`, `#360`) popup backdrop, gutter, shadow, and wide-char safety. |
| `#92` (`4709da8d`): float resize & wheel scrolling | Kept `backlot` `#341` (`8c7ba6b6`) wider floats, wheel scrolling, and stable fast selection. |
| `#106` (`44eb3912`): 1003 hover bleed & Shift-drag | Kept `backlot` `v0.6.24`–`v0.6.26` (`d082b254`, `2e27ccd9`, `6f350ab6`) + `#423` (`cb3b3587`); ported only `1003` any-event `MouseEventKind::Moved` suppression during `active_selection_pane().is_some()` in `f447ddbc` (`mouse.rs`, `pane_mouse.rs`, tested by `any_event_hover_does_not_reach_pane_during_active_local_selection`). |
